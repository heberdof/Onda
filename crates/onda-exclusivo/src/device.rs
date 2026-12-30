//! The sound device behind two small traits, and the ALSA implementation of them.

use crate::format::{Capabilities, DeviceFormat, DsdLayout, Sample};
use alsa::pcm::{Access, Format, HwParams, PCM, State};
use alsa::{Direction, ValueOr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceErrorKind {
    /// The device is gone (unplugged, or the session took it away).
    Gone,
    /// The device does not take the format asked of it.
    Rejected,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceError {
    pub kind: DeviceErrorKind,
    pub message: String,
}

impl DeviceError {
    pub fn new(kind: DeviceErrorKind, message: impl Into<String>) -> Self {
        DeviceError {
            kind,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for DeviceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

/// How many frames a write took, and whether the device had run dry before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Written {
    pub frames: usize,
    /// The device ran out of samples: the promise is broken for that moment, and it is told.
    pub underrun: bool,
}

/// A device by name. It is asked what it accepts, then opened with the agreed format.
pub trait Output: Send {
    /// What the device accepts. Called only while no stream of this output is open.
    /// `file_rate` is added to the rates tried, so that any rate of the file is asked of the device.
    fn capabilities(&mut self, file_rate: u32) -> Result<Capabilities, DeviceError>;
    /// Opens the device with exactly this format.
    fn open(&mut self, format: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError>;
    /// Given by the player before anything is asked of the device: whether the player was told to
    /// stop. An output that waits for a busy device asks it between tries, so that stopping or
    /// closing is not held up by the wait.
    fn give_up_when(&mut self, _stopped: Stopped) {}
}

/// Whether the player was told to stop (see [`Output::give_up_when`]).
pub type Stopped = std::sync::Arc<dyn Fn() -> bool + Send + Sync>;

/// One open stream on the device. Dropping it closes the device.
pub trait Sink: Send {
    /// Writes whole interleaved frames; may take fewer than offered (a short write).
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError>;
    /// Frames written and not yet played. `None`: it says it ran dry, which an unplugged device may say
    /// too before it is gone. Neither the next write nor the drain tells which: such a device may still
    /// be made ready and take whole buffers, and say that they were played. An error: the device is
    /// gone, and how much was played is not known any more.
    fn delay(&mut self) -> Result<Option<u64>, DeviceError> {
        Ok(Some(0))
    }
    fn pause(&mut self, on: bool) -> Result<(), DeviceError>;
    /// Nothing more comes for now: what was written sounds even if it does not fill the device. May be
    /// called again. Answers whether the sound started by this call.
    fn start(&mut self) -> Result<bool, DeviceError> {
        Ok(false)
    }
    /// How far behind [`Sink::delay`] may be, in frames: a device may say what it holds in steps, and
    /// between two of them it holds less than it says.
    fn step(&self) -> u64 {
        0
    }
    /// Waits until everything written was played.
    fn drain(&mut self) -> Result<(), DeviceError>;
    /// Throws away what was written and not yet played.
    fn discard(&mut self);
}

const STANDARD_RATES: [u32; 11] = [
    8000, 11025, 16000, 22050, 32000, 44100, 48000, 88200, 96000, 176400, 192000,
];
/// The rates of DSD in one-byte words, always asked about.
const DSD_RATES: [u32; 4] = [352800, 384000, 705600, 1411200];

/// Whether `rate` is one the device is asked about whatever the file is.
pub(crate) fn probes_always(rate: u32) -> bool {
    STANDARD_RATES.contains(&rate) || DSD_RATES.contains(&rate)
}

fn alsa_format(s: Sample) -> Option<Format> {
    match s {
        Sample::S16 => Some(Format::S16LE),
        Sample::S24 => Some(Format::S243LE),
        Sample::S24In32 => Some(Format::S24LE),
        Sample::S32 => Some(Format::S32LE),
        Sample::Dsd(l) => Some(dsd_format(l)),
        _ => None,
    }
}

fn dsd_format(l: DsdLayout) -> Format {
    match l {
        DsdLayout::U8 => Format::DSDU8,
        DsdLayout::U16Le => Format::DSDU16LE,
        DsdLayout::U16Be => Format::DSDU16BE,
        DsdLayout::U32Le => Format::DSDU32LE,
        DsdLayout::U32Be => Format::DSDU32BE,
    }
}

fn error(context: &str, e: alsa::Error) -> DeviceError {
    let kind = match e.errno() {
        errno::ENODEV | errno::ENOTTY | errno::EIO => DeviceErrorKind::Gone,
        errno::EINVAL => DeviceErrorKind::Rejected,
        _ => DeviceErrorKind::Other,
    };
    DeviceError::new(kind, format!("{context}: {e}"))
}

/// How long a busy device is asked again: the sound server answers the release at once and closes
/// the card a moment later, so the first opening after it may still find the card busy.
const BUSY_TRIES: u32 = 20;
const BUSY_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// `open`, asked again while it answers busy, for at most `BUSY_TRIES` waits of `wait`, and not
/// once more after `stopped` says the player was told to stop.
fn open_while_busy<T>(
    wait: std::time::Duration,
    stopped: &dyn Fn() -> bool,
    mut open: impl FnMut() -> Result<T, alsa::Error>,
) -> Result<T, alsa::Error> {
    let mut tries = 0;
    loop {
        match open() {
            Err(e) if e.errno() == errno::EBUSY && tries < BUSY_TRIES && !stopped() => {
                tries += 1;
                std::thread::sleep(wait);
            }
            other => return other,
        }
    }
}

// The few error numbers used, written out so that no extra crate is needed (Linux values).
mod errno {
    pub const EBUSY: i32 = 16;
    pub const ENODEV: i32 = 19;
    pub const ENOTTY: i32 = 25;
    pub const EINVAL: i32 = 22;
    pub const EPIPE: i32 = 32;
    pub const ESTRPIPE: i32 = 86;
    // An unplugged USB device is reported as an I/O error or as no such device.
    pub const EIO: i32 = 5;
}

/// The number of the sound card an ALSA device name points at, worked out from the name alone: no
/// device is opened and none is listed. `hw:2`, `plughw:2,0` and `hw:CARD=2` give 2; for a card
/// named by its id (`hw:CARD=Audio,DEV=0`, `hw:Audio`) `by_id` is asked once, with that id. A name
/// that is not one of a card (a file, a null device, a plugin chain) gives `None`: there is no
/// card to ask the sound server for.
pub fn card_of(name: &str, by_id: impl Fn(&str) -> Option<u32>) -> Option<u32> {
    const OF_A_CARD: [&str; 14] = [
        "hw",
        "plughw",
        "sysdefault",
        "front",
        "iec958",
        "hdmi",
        "dmix",
        "dsnoop",
        "surround21",
        "surround40",
        "surround41",
        "surround50",
        "surround51",
        "surround71",
    ];
    let (plugin, args) = name.trim().split_once(':')?;
    if !OF_A_CARD.contains(&plugin) {
        return None;
    }
    let first = args.split(',').next()?.trim().trim_matches('\'');
    let card = first.strip_prefix("CARD=").unwrap_or(first);
    if first.contains('=') && !first.starts_with("CARD=") {
        return None;
    }
    match card.parse::<u32>() {
        Ok(number) => Some(number),
        Err(_) if card.is_empty() => None,
        Err(_) => by_id(card),
    }
}

/// The number of the card whose id is `id`, as the sound library answers for that one name.
pub fn card_by_id(id: &str) -> Option<u32> {
    let id = std::ffi::CString::new(id).ok()?;
    alsa::card::Card::from_str(&id)
        .ok()
        .and_then(|card| u32::try_from(card.get_index()).ok())
}

/// What a card is, where the sound library says so without anything being opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A card on the USB bus.
    Usb,
}

/// A playback device the sound library lists: the name ALSA opens, the name to show, and what kind
/// it is when that is known without opening or disturbing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub label: String,
    pub kind: Option<Kind>,
}

/// The name ALSA opens for device `device` of the card whose identifier is `card_id`: by the card's
/// identifier, never by its number, which changes from one start to the next.
pub fn hw_name(card_id: &str, device: u32) -> String {
    format!("hw:CARD={card_id},DEV={device}")
}

/// The kind of a card from its long name (ALSA writes "at usb-..." for a card on the USB bus).
fn kind_of(long_name: &str) -> Option<Kind> {
    long_name.contains(" at usb-").then_some(Kind::Usb)
}

/// The playback devices of the cards the sound library knows, by asking each card's control
/// interface; no device is opened for sound and none is asked what it accepts. Never run by a test
/// or by a build of this program for its own sake: what is listed is the machine's own.
pub fn list_playback_devices() -> Vec<Listed> {
    let mut found = Vec::new();
    for card in alsa::card::Iter::new().flatten() {
        let Ok(ctl) = alsa::ctl::Ctl::from_card(&card, false) else {
            continue;
        };
        let Ok(info) = ctl.card_info() else {
            continue;
        };
        let Ok(id) = info.get_id().map(str::to_owned) else {
            continue;
        };
        let card_name = card.get_name().unwrap_or_else(|_| id.clone());
        let kind = card.get_longname().ok().as_deref().and_then(kind_of);
        let devices: Vec<(u32, String)> = (0..32u32)
            .filter_map(|device| {
                let pcm = ctl.pcm_info(device, 0, Direction::Playback).ok()?;
                Some((device, pcm.get_name().unwrap_or_default().to_owned()))
            })
            .collect();
        let several = devices.len() > 1;
        for (device, pcm_name) in devices {
            let label = if several && !pcm_name.is_empty() {
                format!("{card_name}: {pcm_name}")
            } else {
                card_name.clone()
            };
            found.push(Listed {
                name: hw_name(&id, device),
                label,
                kind,
            });
        }
    }
    found
}

/// An ALSA device given by name. The name is whatever the caller was handed; this code never
/// lists cards or devices.
pub struct AlsaOutput {
    name: String,
    stopped: Option<Stopped>,
}

impl AlsaOutput {
    pub fn new(name: impl Into<String>) -> Self {
        AlsaOutput {
            name: name.into(),
            stopped: None,
        }
    }

    /// The device opened, asked again while it is busy for a moment, until the player is stopped.
    fn open_pcm(&self) -> Result<PCM, DeviceError> {
        let stopped = || self.stopped.as_ref().is_some_and(|stopped| stopped());
        open_while_busy(BUSY_WAIT, &stopped, || {
            PCM::new(&self.name, Direction::Playback, false)
        })
        .map_err(|e| error("open", e))
    }
}

impl Output for AlsaOutput {
    fn give_up_when(&mut self, stopped: Stopped) {
        self.stopped = Some(stopped);
    }

    fn capabilities(&mut self, file_rate: u32) -> Result<Capabilities, DeviceError> {
        let pcm = self.open_pcm()?;
        let hw = HwParams::any(&pcm).map_err(|e| error("hw params", e))?;
        let mut caps = Capabilities::default();
        for s in [Sample::S16, Sample::S24, Sample::S24In32, Sample::S32] {
            if hw.test_format(alsa_format(s).unwrap()).is_ok() {
                caps.samples.push(s);
            }
        }
        for l in DsdLayout::PREFERRED {
            if hw.test_format(dsd_format(l)).is_ok() {
                caps.dsd.push(l);
            }
        }
        let mut rates = STANDARD_RATES.to_vec();
        // The rates of DSD in one-byte words (DSD64 to DSD512 in the 44.1 kHz family), and the
        // neighbours of the rate asked: DSD is asked as the rate of DoP, and its native layouts
        // take twice that and half of it.
        rates.extend(DSD_RATES);
        rates.extend([file_rate, file_rate * 2, file_rate / 2]);
        rates.sort_unstable();
        rates.dedup();
        caps.rates = rates.into_iter().filter(|r| hw.test_rate(*r).is_ok()).collect();
        caps.channels = (1..=8).filter(|c| hw.test_channels(*c).is_ok()).collect();
        Ok(caps)
    }

    fn open(&mut self, f: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        let format = alsa_format(f.sample)
            .ok_or_else(|| DeviceError::new(DeviceErrorKind::Rejected, "not an integer format"))?;
        let pcm = self.open_pcm()?;
        let (can_pause, period) = {
            let hw = HwParams::any(&pcm).map_err(|e| error("hw params", e))?;
            hw.set_access(Access::RWInterleaved)
                .map_err(|e| error("access", e))?;
            hw.set_format(format).map_err(|e| error("format", e))?;
            hw.set_channels(f.channels).map_err(|e| error("channels", e))?;
            // The exact rate, and no resampling inside the device layer.
            hw.set_rate_resample(false).map_err(|e| error("resample", e))?;
            hw.set_rate(f.rate, ValueOr::Nearest)
                .map_err(|e| error("rate", e))?;
            pcm.hw_params(&hw).map_err(|e| error("hw params", e))?;
            if hw.get_rate().map_err(|e| error("rate", e))? != f.rate {
                return Err(DeviceError::new(
                    DeviceErrorKind::Rejected,
                    "the device would change the rate",
                ));
            }
            let period = hw.get_period_size().map_err(|e| error("period", e))?;
            (hw.can_pause(), period.max(0) as u64)
        };
        {
            // Start only when the buffer is full, so that a slow first write does not run dry.
            let hw = pcm.hw_params_current().map_err(|e| error("hw params", e))?;
            let sw = pcm.sw_params_current().map_err(|e| error("sw params", e))?;
            let buffer = hw.get_buffer_size().map_err(|e| error("buffer", e))?;
            sw.set_start_threshold(buffer).map_err(|e| error("start", e))?;
            pcm.sw_params(&sw).map_err(|e| error("sw params", e))?;
        }
        Ok(Box::new(AlsaSink {
            pcm,
            frame_bytes: f.frame_bytes(),
            can_pause,
            period,
        }))
    }
}

/// The frames the device holds, by its own answer; `None` if it says it ran dry.
fn held(told: alsa::Result<alsa::pcm::Frames>) -> Result<Option<u64>, DeviceError> {
    match told.map_err(|e| error("delay", e)) {
        Ok(frames) => Ok(Some(frames.max(0) as u64)),
        Err(e) if e.kind == DeviceErrorKind::Gone => Err(e),
        Err(_) => Ok(None),
    }
}

struct AlsaSink {
    pcm: PCM,
    frame_bytes: usize,
    can_pause: bool,
    /// The device tells of the sound at least once in this many frames.
    period: u64,
}

impl Sink for AlsaSink {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        let io = self.pcm.io_bytes();
        let mut underrun = false;
        loop {
            match io.writei(&frames[..frames.len() - frames.len() % self.frame_bytes]) {
                Ok(n) => return Ok(Written { frames: n, underrun }),
                Err(e) if e.errno() == errno::EPIPE => {
                    // Ran dry: prepare again, say so, and write the same frames again.
                    self.pcm.prepare().map_err(|e| error("recover", e))?;
                    underrun = true;
                }
                Err(e) if e.errno() == errno::ESTRPIPE => {
                    self.pcm
                        .recover(e.errno(), true)
                        .map_err(|e| error("resume", e))?;
                    underrun = true;
                }
                Err(e) => return Err(error("write", e)),
            }
        }
    }

    fn delay(&mut self) -> Result<Option<u64>, DeviceError> {
        held(self.pcm.delay())
    }

    fn pause(&mut self, on: bool) -> Result<(), DeviceError> {
        // A device that cannot pause in hardware is simply not fed while paused; the silence that
        // follows its last samples is a pause, not a break, and the player does not count it.
        if self.can_pause && matches!(self.pcm.state(), State::Running | State::Paused) {
            self.pcm.pause(on).map_err(|e| error("pause", e))?;
        } else if !on && self.pcm.state() == State::XRun {
            self.pcm.prepare().map_err(|e| error("prepare", e))?;
        }
        Ok(())
    }

    fn start(&mut self) -> Result<bool, DeviceError> {
        // an empty stream cannot be started: the device answers that it ran dry
        let start = self.pcm.state() == State::Prepared && self.delay()?.is_some_and(|held| held > 0);
        if start {
            self.pcm.start().map_err(|e| error("start", e))?;
        }
        Ok(start)
    }

    fn step(&self) -> u64 {
        self.period
    }

    fn drain(&mut self) -> Result<(), DeviceError> {
        match self.pcm.drain() {
            // it ran dry just before: all of it was played
            Err(e) if e.errno() == errno::EPIPE => Ok(()),
            other => other.map_err(|e| error("drain", e)),
        }
    }

    fn discard(&mut self) {
        // Dropped, then ready again: the stream stays open for the writing that follows a seek.
        let _ = self.pcm.drop();
        let _ = self.pcm.prepare();
    }
}

#[cfg(test)]
mod tests {
    use super::{BUSY_TRIES, DeviceErrorKind, Kind, card_of, errno, held, hw_name, kind_of, open_while_busy};

    #[test]
    fn a_device_that_ran_dry_and_one_that_is_gone_do_not_say_what_they_hold() {
        let failed = |errno| held(Err(alsa::Error::new("snd_pcm_delay", errno)));
        assert_eq!(held(Ok(441)).unwrap(), Some(441));
        assert_eq!(held(Ok(-3)).unwrap(), Some(0));
        assert_eq!(failed(errno::EPIPE).unwrap(), None);
        assert_eq!(failed(errno::ENODEV).unwrap_err().kind, DeviceErrorKind::Gone);
    }

    #[test]
    fn a_device_busy_for_a_moment_is_asked_again_and_one_busy_for_good_is_given_up() {
        let none = std::time::Duration::ZERO;
        let going_on = || false;
        let mut asked = 0;
        let opened = open_while_busy(none, &going_on, || {
            asked += 1;
            if asked < 4 {
                Err(alsa::Error::new("snd_pcm_open", errno::EBUSY))
            } else {
                Ok(asked)
            }
        });
        assert_eq!(opened.unwrap(), 4, "opened once the server let the card go");
        let mut asked = 0;
        let busy = open_while_busy(none, &going_on, || -> Result<(), _> {
            asked += 1;
            Err(alsa::Error::new("snd_pcm_open", errno::EBUSY))
        });
        assert_eq!(busy.unwrap_err().errno(), errno::EBUSY);
        assert_eq!(asked, BUSY_TRIES + 1, "given up after the last try");
        // any other failure is not asked again
        let mut asked = 0;
        let gone = open_while_busy(none, &going_on, || -> Result<(), _> {
            asked += 1;
            Err(alsa::Error::new("snd_pcm_open", errno::ENODEV))
        });
        assert!(gone.is_err() && asked == 1);
    }

    #[test]
    fn a_stop_ends_the_wait_for_a_busy_device_at_the_next_try() {
        let none = std::time::Duration::ZERO;
        let asked = std::cell::Cell::new(0);
        // the player is told to stop after the third try
        let stopped = || asked.get() >= 3;
        let busy = open_while_busy(none, &stopped, || -> Result<(), _> {
            asked.set(asked.get() + 1);
            Err(alsa::Error::new("snd_pcm_open", errno::EBUSY))
        });
        assert_eq!(
            busy.unwrap_err().errno(),
            errno::EBUSY,
            "still busy: the player is told so"
        );
        assert_eq!(asked.get(), 3, "not asked again once stopped");
    }

    #[test]
    fn a_listed_device_is_named_by_the_cards_identifier_and_the_kind_is_known_only_where_it_is_written() {
        assert_eq!(hw_name("Example", 0), "hw:CARD=Example,DEV=0");
        assert_eq!(hw_name("Other", 3), "hw:CARD=Other,DEV=3");
        assert_eq!(
            kind_of("Example Maker USB DAC at usb-0000:00:14.0-3, high speed"),
            Some(Kind::Usb)
        );
        assert_eq!(kind_of("Example Board at 0xfe000000 irq 30"), None);
        assert_eq!(kind_of(""), None);
    }

    #[test]
    fn the_card_comes_from_the_name_and_nothing_is_opened() {
        let by_id = |id: &str| (id == "Audio").then_some(5);
        assert_eq!(card_of("hw:2", by_id), Some(2));
        assert_eq!(card_of("plughw:3,1", by_id), Some(3));
        assert_eq!(card_of("hw:CARD=4,DEV=0", by_id), Some(4));
        assert_eq!(card_of("hw:CARD=Audio,DEV=0", by_id), Some(5));
        assert_eq!(card_of("hw:Audio", by_id), Some(5));
        assert_eq!(card_of("hw:CARD=Missing", by_id), None);
        assert_eq!(card_of("front:CARD=Audio,DEV=0", by_id), Some(5));
        assert_eq!(card_of("test_file", by_id), None);
        assert_eq!(card_of("file:/tmp/x", by_id), None);
        assert_eq!(card_of("default", by_id), None);
        assert_eq!(card_of("hw:DEV=0", by_id), None);
        assert_eq!(card_of("hw:", by_id), None);
    }
}
