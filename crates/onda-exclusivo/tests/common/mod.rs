//! Shared by the test binaries: the environment barrier, the private ALSA devices that write to a
//! file, a fake device of our own, and makers of sound files from samples the tests know.
#![allow(dead_code)]

#[path = "../private_root/mod.rs"]
pub mod private_root;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use onda_exclusivo::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

const SLOTS: usize = 256;
static ONCE: Once = Once::new();
static NEXT_SLOT: AtomicUsize = AtomicUsize::new(0);

/// The environment of the barrier: no sound server, a private ALSA configuration, private folders.
fn barrier_env(dir: &Path) -> Vec<(&'static str, String)> {
    let p = |n: &str| dir.join(n).to_string_lossy().into_owned();
    vec![
        ("ALSA_CONFIG_PATH", p("alsa.conf")),
        ("PULSE_SERVER", p("no-such-pulse")),
        ("PIPEWIRE_REMOTE", p("no-such-pipewire")),
        ("XDG_CONFIG_HOME", p("xdg/config")),
        ("XDG_DATA_HOME", p("xdg/data")),
        ("XDG_CACHE_HOME", p("xdg/cache")),
        ("XDG_STATE_HOME", p("xdg/state")),
        ("XDG_RUNTIME_DIR", p("xdg/run")),
        ("GST_REGISTRY", p("registry.bin")),
        ("LANG", "C".into()),
    ]
}

/// Must be the first line of every test. Sets the barrier once, proves it in a child process
/// (the names `default` and `hw:0` must be unknown), and only then lets GStreamer or ALSA be touched.
pub fn barrier() {
    if let Ok(name) = std::env::var("ONDA_PROBE") {
        probe_child(&name);
    }
    ONCE.call_once(|| {
        // SAFETY: runs once, before this process starts any other thread that reads the environment.
        unsafe { private_root::make() };
        let dir = private_root::root();
        for d in ["xdg/config", "xdg/data", "xdg/cache", "xdg/state", "xdg/run"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let mut conf = String::from("pcm.nulo { type null }\n");
        for i in 0..SLOTS {
            conf += &format!(
                "pcm.s{i:03} {{ type file\n slave.pcm \"nulo\"\n file \"{}/s{i:03}.raw\"\n format raw }}\n",
                dir.display()
            );
        }
        std::fs::write(dir.join("alsa.conf"), conf).unwrap();
        // The proof comes before anything else touches ALSA, and it does not go on after a failure.
        for name in ["default", "hw:0"] {
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.env_clear().env("ONDA_PROBE", name);
            for (k, v) in barrier_env(&dir) {
                cmd.env(k, v);
            }
            let test = std::thread::current().name().unwrap_or("").to_string();
            cmd.args(["--exact", &test, "--nocapture", "--test-threads=1"]);
            let out = cmd.output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                text.contains(&format!("BARRIER-OK {name}")),
                "THE BARRIER IS NOT PROVED for {name}: stop. Child said: {text} {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        for (k, v) in barrier_env(&dir) {
            // Safety: runs once, before this process starts any other thread that reads the environment.
            unsafe { std::env::set_var(k, v) };
        }
        for k in [
            "DBUS_SESSION_BUS_ADDRESS",
            "WAYLAND_DISPLAY",
            "DISPLAY",
            "ALSA_CONFIG_DIR",
            "ALSA_CONFIG_UCM",
        ] {
            unsafe { std::env::remove_var(k) };
        }
        gst::init().unwrap();
    });
}

/// In the child: opens the name for playback, non-blocking, writes nothing. Only "unknown name" proves it.
fn probe_child(name: &str) -> ! {
    use alsa::{Direction, pcm::PCM};
    match PCM::new(name, Direction::Playback, true) {
        Err(e) if e.errno() == 2 => println!("BARRIER-OK {name}"),
        Err(e) => println!("BARRIER-BAD {name}: failed in another way: {e}"),
        Ok(_) => println!("BARRIER-BAD {name}: it opened"),
    }
    std::process::exit(0)
}

/// A private device that writes what it receives to a file; one per opening.
pub fn slot() -> (String, PathBuf) {
    let i = NEXT_SLOT.fetch_add(1, Ordering::SeqCst);
    assert!(i < SLOTS);
    (
        format!("s{i:03}"),
        private_root::root().join(format!("s{i:03}.raw")),
    )
}

/// Opens one slot after the other, one per opening of the device, and tells their files.
pub struct Numbered {
    names: Vec<String>,
    next: usize,
}

pub fn numbered(openings: usize) -> (Numbered, Vec<PathBuf>) {
    let slots: Vec<_> = (0..openings).map(|_| slot()).collect();
    let names = slots.iter().map(|s| s.0.clone()).collect();
    (
        Numbered { names, next: 0 },
        slots.into_iter().map(|s| s.1).collect(),
    )
}

impl Output for Numbered {
    fn capabilities(&mut self, rate: u32) -> Result<Capabilities, DeviceError> {
        AlsaOutput::new(self.names[self.next.min(self.names.len() - 1)].clone()).capabilities(rate)
    }
    fn open(&mut self, f: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        let name = self
            .names
            .get(self.next)
            .ok_or(DeviceError::new(DeviceErrorKind::Other, "no slot"))?;
        self.next += 1;
        AlsaOutput::new(name.clone()).open(f)
    }
}

/// Plays the files to the end and returns every event.
pub fn play(output: impl Output + 'static, files: &[PathBuf]) -> Vec<Event> {
    let player = Player::start(Box::new(output), files.to_vec());
    let mut events = Vec::new();
    loop {
        let e = player
            .events()
            .recv_timeout(Duration::from_secs(60))
            .expect("the player went silent");
        let end = matches!(e, Event::Ended(_));
        events.push(e);
        if end {
            return events;
        }
    }
}

// ---- samples the tests know ----

/// Interleaved integer samples of `bits` bits: the extremes first, then a pattern that shows a
/// shifted, swapped or dropped sample (every position and channel has a value of its own).
pub fn pattern(bits: u32, channels: u32, frames: usize, seed: u64) -> Vec<i32> {
    let (min, max) = (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1);
    let fixed = [min, max, 0, -1, 1, min + 1, max - 1, 0, max, min];
    let mut x = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1;
    let mut out = Vec::new();
    for f in 0..frames {
        for c in 0..channels as usize {
            let v = if f < fixed.len() {
                fixed[(f + c * 3) % fixed.len()]
            } else {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let span = (max - min + 1) as u64;
                min + ((x >> 3) % span) as i64
            };
            out.push(v as i32);
        }
    }
    out
}

pub fn sample_for(bits: u32) -> Sample {
    match bits {
        16 => Sample::S16,
        24 => Sample::S24,
        _ => Sample::S32,
    }
}

/// Integer values as little endian bytes of a sample format (the value is as given, sign included).
pub fn to_bytes(values: &[i32], s: Sample) -> Vec<u8> {
    let mut out = Vec::new();
    for v in values {
        match s {
            Sample::S16 => out.extend((*v as i16).to_le_bytes()),
            Sample::S24 => out.extend(&v.to_le_bytes()[..3]),
            _ => out.extend(v.to_le_bytes()),
        }
    }
    out
}

pub fn from_bytes(b: &[u8], s: Sample) -> Vec<i32> {
    b.chunks_exact(s.bytes())
        .map(|c| match s {
            Sample::S16 => i16::from_le_bytes([c[0], c[1]]) as i32,
            Sample::S24 => i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8,
            Sample::S24In32 => (i32::from_le_bytes([c[0], c[1], c[2], c[3]]) << 8) >> 8,
            _ => i32::from_le_bytes([c[0], c[1], c[2], c[3]]),
        })
        .collect()
}

/// Compares every sample's value. Returns (compared, different) and fails on a length difference.
pub fn compare(expected: &[i32], got: &[i32]) -> (usize, usize) {
    assert_eq!(
        expected.len(),
        got.len(),
        "the device received a different number of samples"
    );
    let different = expected.iter().zip(got).filter(|(a, b)| a != b).count();
    (expected.len(), different)
}

pub static COUNTS: Mutex<(usize, usize)> = Mutex::new((0, 0));

/// Compares and fails on any difference; adds to the running totals printed by the test.
pub fn assert_same(expected: &[i32], got: &[i32], what: &str) {
    let (n, d) = compare(expected, got);
    let mut t = COUNTS.lock().unwrap();
    t.0 += n;
    t.1 += d;
    assert_eq!(d, 0, "{what}: {d} of {n} samples differ");
}

pub fn print_totals(test: &str) {
    let t = COUNTS.lock().unwrap();
    eprintln!("COUNTS {test}: compared {} samples, {} differ", t.0, t.1);
}

// ---- files made from known samples ----

pub fn write_wav(path: &Path, values: &[i32], bits: u32, rate: u32, channels: u32) {
    let data = to_bytes(values, sample_for(bits));
    let mut b = Vec::new();
    b.extend(b"RIFF");
    b.extend((36 + data.len() as u32).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend((channels as u16).to_le_bytes());
    b.extend(rate.to_le_bytes());
    b.extend((rate * channels * bits / 8).to_le_bytes());
    b.extend(((channels * bits / 8) as u16).to_le_bytes());
    b.extend((bits as u16).to_le_bytes());
    b.extend(b"data");
    b.extend((data.len() as u32).to_le_bytes());
    b.extend(data);
    std::fs::write(path, b).unwrap();
}

/// A WAV of 32-bit floats (the values may go beyond full scale).
pub fn write_wav_float(path: &Path, values: &[f32], rate: u32, channels: u32) {
    let mut b = Vec::new();
    let data: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    b.extend(b"RIFF");
    b.extend((36 + data.len() as u32).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(3u16.to_le_bytes());
    b.extend((channels as u16).to_le_bytes());
    b.extend(rate.to_le_bytes());
    b.extend((rate * channels * 4).to_le_bytes());
    b.extend(((channels * 4) as u16).to_le_bytes());
    b.extend(32u16.to_le_bytes());
    b.extend(b"data");
    b.extend((data.len() as u32).to_le_bytes());
    b.extend(data);
    std::fs::write(path, b).unwrap();
}

/// Encodes raw interleaved samples through GStreamer's encoder chain, e.g. "flacenc".
pub fn encode(path: &Path, values: &[i32], bits: u32, rate: u32, channels: u32, chain: &str) {
    let pipeline = gst::parse::launch(&format!(
        "appsrc name=src format=time ! {chain} ! filesink location=\"{}\"",
        path.display()
    ))
    .unwrap()
    .downcast::<gst::Pipeline>()
    .unwrap();
    let src = pipeline
        .by_name("src")
        .unwrap()
        .downcast::<gst_app::AppSrc>()
        .unwrap();
    let fmt = match bits {
        16 => gstreamer_audio::AudioFormat::S16le,
        24 => gstreamer_audio::AudioFormat::S24le,
        _ => gstreamer_audio::AudioFormat::S32le,
    };
    let info = gstreamer_audio::AudioInfo::builder(fmt, rate, channels)
        .build()
        .unwrap();
    src.set_caps(Some(&info.to_caps().unwrap()));
    pipeline.set_state(gst::State::Playing).unwrap();
    src.push_buffer(gst::Buffer::from_slice(to_bytes(values, sample_for(bits))))
        .unwrap();
    src.end_of_stream().unwrap();
    let bus = pipeline.bus().unwrap();
    for msg in bus.iter_timed(gst::ClockTime::from_seconds(60)) {
        match msg.view() {
            gst::MessageView::Eos(_) => break,
            gst::MessageView::Error(e) => panic!("encoding failed: {} {:?}", e.error(), e.debug()),
            _ => {}
        }
    }
    pipeline.set_state(gst::State::Null).unwrap();
}

// ---- a device of our own, for what a file device cannot do ----

#[derive(Default)]
pub struct FakeState {
    pub opens: Vec<DeviceFormat>,
    /// What each opening received.
    pub received: Vec<Vec<u8>>,
    pub drained: usize,
    pub discarded: usize,
    /// For each discard: how many bytes the current opening had received at that moment.
    pub marks: Vec<usize>,
    pub pauses: Vec<bool>,
    /// Frames written over all openings.
    pub frames: u64,
}

#[derive(Clone)]
pub struct Fake {
    pub caps: Capabilities,
    pub state: Arc<Mutex<FakeState>>,
    /// At most this many frames per write (a short write).
    pub max_frames: usize,
    /// The write that reports the device ran dry (counted from 0), once.
    pub underrun_at_write: Option<usize>,
    /// The device goes away once this many frames were written.
    pub gone_after: Option<u64>,
    /// Sleep per write, to give a test time to act.
    pub write_delay: Duration,
}

impl Fake {
    pub fn new(caps: Capabilities) -> Fake {
        Fake {
            caps,
            state: Arc::default(),
            max_frames: usize::MAX,
            underrun_at_write: None,
            gone_after: None,
            write_delay: Duration::ZERO,
        }
    }
}

pub fn caps(samples: &[Sample], rates: &[u32], channels: &[u32]) -> Capabilities {
    Capabilities {
        samples: samples.to_vec(),
        rates: rates.to_vec(),
        channels: channels.to_vec(),
        dsd: Vec::new(),
    }
}

struct FakeSink {
    fake: Fake,
    writes: usize,
    frame_bytes: usize,
}

impl Output for Fake {
    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        Ok(self.caps.clone())
    }
    fn open(&mut self, f: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        let mut s = self.state.lock().unwrap();
        s.opens.push(f);
        s.received.push(Vec::new());
        Ok(Box::new(FakeSink {
            fake: self.clone(),
            writes: 0,
            frame_bytes: f.frame_bytes(),
        }))
    }
}

impl Sink for FakeSink {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        std::thread::sleep(self.fake.write_delay);
        let mut s = self.fake.state.lock().unwrap();
        if self.fake.gone_after.is_some_and(|n| s.frames >= n) {
            return Err(DeviceError::new(DeviceErrorKind::Gone, "the device went away"));
        }
        let n = (frames.len() / self.frame_bytes).min(self.fake.max_frames);
        let n = match self.fake.gone_after {
            Some(limit) => n.min((limit - s.frames) as usize),
            None => n,
        };
        let underrun = self.fake.underrun_at_write == Some(self.writes);
        self.writes += 1;
        s.received
            .last_mut()
            .unwrap()
            .extend_from_slice(&frames[..n * self.frame_bytes]);
        s.frames += n as u64;
        Ok(Written { frames: n, underrun })
    }
    fn pause(&mut self, on: bool) -> Result<(), DeviceError> {
        self.fake.state.lock().unwrap().pauses.push(on);
        Ok(())
    }
    fn drain(&mut self) -> Result<(), DeviceError> {
        self.fake.state.lock().unwrap().drained += 1;
        Ok(())
    }
    fn discard(&mut self) {
        let mut s = self.fake.state.lock().unwrap();
        s.discarded += 1;
        let at = s.received.last().map_or(0, |r| r.len());
        s.marks.push(at);
    }
}

/// The sample format of the device in the n-th track that started.
pub fn device_sample(events: &[Event], n: usize) -> Sample {
    events
        .iter()
        .filter_map(|e| match e {
            Event::TrackStarted { device, .. } => Some(device.sample),
            _ => None,
        })
        .nth(n)
        .unwrap()
}

/// Makes a lossy file from known samples: a WAV of ours goes through the encoder chain.
pub fn encode_lossy(path: &Path, values: &[i32], rate: u32, channels: u32, chain: &str) {
    let wav = path.with_extension("src.wav");
    write_wav(&wav, values, 16, rate, channels);
    let pipeline = gst::parse::launch(&format!(
        "filesrc location=\"{}\" ! wavparse ! audioconvert ! {chain} ! filesink location=\"{}\"",
        wav.display(),
        path.display()
    ))
    .unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    let bus = pipeline.bus().unwrap();
    for msg in bus.iter_timed(gst::ClockTime::from_seconds(60)) {
        match msg.view() {
            gst::MessageView::Eos(_) => break,
            gst::MessageView::Error(e) => panic!("encoding failed: {}", e.error()),
            _ => {}
        }
    }
    pipeline.set_state(gst::State::Null).unwrap();
}

/// An AIFF file (big endian samples) written by hand: `bits` is 8, 16, 24 or 32.
pub fn write_aiff(path: &Path, values: &[i32], bits: u32, rate: u32, channels: u32) {
    let bytes = (bits / 8) as usize;
    let mut data = Vec::new();
    for v in values {
        data.extend_from_slice(&v.to_be_bytes()[4 - bytes..]);
    }
    // The rate as an 80-bit extended float.
    let exp = 31 - rate.leading_zeros();
    let mantissa = (rate as u64) << (63 - exp);
    let mut ext = ((16383 + exp) as u16).to_be_bytes().to_vec();
    ext.extend(mantissa.to_be_bytes());
    let frames = (values.len() / channels as usize) as u32;
    let mut b = Vec::new();
    b.extend(b"FORM");
    b.extend((4 + 8 + 18 + 8 + 8 + data.len() as u32).to_be_bytes());
    b.extend(b"AIFFCOMM");
    b.extend(18u32.to_be_bytes());
    b.extend((channels as u16).to_be_bytes());
    b.extend(frames.to_be_bytes());
    b.extend((bits as u16).to_be_bytes());
    b.extend(ext);
    b.extend(b"SSND");
    b.extend((8 + data.len() as u32).to_be_bytes());
    b.extend([0u8; 8]);
    b.extend(data);
    std::fs::write(path, b).unwrap();
}

// ---- driving a player in the seek tests ----

/// Waits until the position reaches `frames` (or the player is over).
pub fn wait_pos(player: &Player, frames: u64) {
    let start = std::time::Instant::now();
    while player.position().frames < frames {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "the position never reached {frames}: {:?}, and the player said {:?}",
            player.position(),
            player.events().try_iter().collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Reads events until one satisfies `want`, which is included in what comes back.
pub fn events_until(player: &Player, want: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut seen = Vec::new();
    loop {
        let e = player
            .events()
            .recv_timeout(Duration::from_secs(30))
            .expect("no event");
        let hit = want(&e);
        seen.push(e);
        if hit {
            return seen;
        }
    }
}

/// Everything up to the end of the queue.
pub fn finish(player: &Player) -> Vec<Event> {
    events_until(player, |e| matches!(e, Event::Ended(_)))
}

/// What one opening of a fake device received, cut at each discard: the first part is what was
/// written before the first seek, the last what was written after the last one.
pub fn parts(state: &Mutex<FakeState>, opening: usize) -> Vec<Vec<u8>> {
    let s = state.lock().unwrap();
    let all = &s.received[opening];
    let mut cuts = vec![0];
    cuts.extend(s.marks.iter().copied().filter(|m| *m <= all.len()));
    cuts.push(all.len());
    cuts.windows(2).map(|w| all[w[0]..w[1]].to_vec()).collect()
}
