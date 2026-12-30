//! What every test binary of Onda shares: the barrier that keeps a test away from this machine's
//! sound, bus and screen; a sink that keeps the samples; files the tests make themselves.
#![allow(dead_code)]

#[path = "../../../onda-exclusivo/tests/die_with_parent/mod.rs"]
pub mod die_with_parent;
pub mod formats;
#[path = "../../../onda-exclusivo/tests/holding/mod.rs"]
pub mod holding;
pub mod lost;
#[path = "../../../onda-exclusivo/tests/private_root/mod.rs"]
pub mod private_root;
pub mod refused;
pub mod server;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Once},
    time::{Duration, Instant},
};

use gstreamer as gst;
use gstreamer::prelude::*;
use gtk4 as gtk;

use die_with_parent::SpawnTied as _;

static BARRIER: Once = Once::new();

/// The folder of this test binary's private files (configuration, runtime, home): one per process,
/// removed when the process ends.
pub fn barrier_root() -> PathBuf {
    private_root::root()
}

/// The private runtime folder, where the private display has its socket.
fn runtime_folder() -> PathBuf {
    private_root::sockets().join("run")
}

/// The environment of a child process of a test (the private bus, the private display): the same
/// barrier, and nothing of the owner's session.
pub fn barrier_env() -> Vec<(&'static str, String)> {
    // each program has a library of its own: the Fila that one kept would come back in another
    static DATA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let data = DATA.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = barrier_root();
    let at = |name: &str| root.join(name).to_string_lossy().into_owned();
    let mut env = vec![
        ("PULSE_SERVER", at("no-pulse")),
        ("PIPEWIRE_REMOTE", at("no-pipewire")),
        ("ALSA_CONFIG_PATH", at("alsa.conf")),
        ("XDG_CONFIG_HOME", at("config")),
        ("XDG_DATA_HOME", at(&format!("data{data}"))),
        ("XDG_CACHE_HOME", at("cache")),
        ("XDG_STATE_HOME", at("state")),
        ("XDG_RUNTIME_DIR", runtime_folder().to_string_lossy().into_owned()),
        ("HOME", at("home")),
    ];
    // a child process lets GStreamer choose the processor's decoders, as this process does
    if let Some(ranks) = CARD_DECODERS.get().filter(|names| !names.is_empty()) {
        let list: Vec<String> = ranks.iter().map(|name| format!("{name}:0")).collect();
        env.push(("GST_PLUGIN_FEATURE_RANK", list.join(",")));
    }
    env
}

/// The video decoders of a card, found in the registry once GStreamer has started.
static CARD_DECODERS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Plugins whose decoders work through a video card (or another chip that is not the processor).
const CARD_PLUGINS: &[&str] = &[
    "nvcodec",
    "va",
    "vaapi",
    "v4l2codecs",
    "msdk",
    "qsv",
    "vulkan",
    "d3d11",
    "amfcodec",
];

/// Lowers the rank of every video decoder of a card to none, so that GStreamer takes the processor's:
/// a test must pass on a machine with no card that decodes, and on one with.
fn processor_decoders_only() {
    let mut names = Vec::new();
    for feature in gst::Registry::get().features(gst::ElementFactory::static_type()) {
        let Ok(factory) = feature.downcast::<gst::ElementFactory>() else {
            continue;
        };
        let from_card = factory
            .plugin_name()
            .is_some_and(|plugin| CARD_PLUGINS.contains(&plugin.as_str()));
        if from_card && factory.klass().contains("Decoder") && factory.klass().contains("Video") {
            factory.set_rank(gst::Rank::NONE);
            names.push(factory.name().to_string());
        }
    }
    let _ = CARD_DECODERS.set(names);
}

/// The first line of every test: sets the barrier in this process, once, before GStreamer, GTK or
/// D-Bus is touched. Sound can only go to the sinks the test hands over.
/// How many file devices the private ALSA configuration has.
pub const FILE_DEVICES: usize = 64;

/// A file device of the private ALSA configuration that no other test of this process has: its name
/// and the file it writes (the file is made when the device is opened).
pub fn file_device() -> (String, PathBuf) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    assert!(
        n < FILE_DEVICES,
        "the private configuration has {FILE_DEVICES} file devices"
    );
    (format!("test_out{n}"), barrier_root().join(format!("out{n}.raw")))
}

pub fn setup() {
    BARRIER.call_once(|| {
        // SAFETY: this runs once, first, before any thread of the test reads the environment.
        let shared = unsafe { private_root::make() };
        let root = barrier_root();
        for dir in ["config", "data", "cache", "state", "home"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::create_dir(runtime_folder()).unwrap();
        std::fs::set_permissions(
            runtime_folder(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        // the test's own devices, of the kinds that touch nothing, and no `default`: a null one, one that
        // writes to /dev/null, and `FILE_DEVICES` that each write to a file of the barrier's own (for
        // tests that read what reached the device). The library reads this file once, so it is written
        // whole, here, before any test opens a device.
        let mut conf = String::from(
            "pcm.test_null { type null }\npcm.test_file { type file\n slave.pcm \"test_null\"\n file \"/dev/null\"\n format raw }\n",
        );
        for n in 0..FILE_DEVICES {
            conf.push_str(&format!(
                "pcm.test_out{n} {{ type file\n slave.pcm \"test_null\"\n file \"{}\"\n format raw }}\n",
                root.join(format!("out{n}.raw")).display()
            ));
        }
        // and three that take two channels and no other count (a multi device that binds two channels in
        // front of a file), for the test of a track the device refuses
        for n in 0..3 {
            conf.push_str(&format!(
                "pcm.onda_two_{n} {{ type multi\n slaves.a.pcm \"onda_two_file_{n}\"\n slaves.a.channels 2\n bindings.0.slave a\n bindings.0.channel 0\n bindings.1.slave a\n bindings.1.channel 1 }}\npcm.onda_two_file_{n} {{ type file\n slave.pcm \"test_null\"\n file \"{}\"\n format raw }}\n",
                root.join(format!("two{n}.raw")).display()
            ));
        }
        std::fs::write(root.join("alsa.conf"), conf).unwrap();
        // SAFETY: this runs once, first, before any thread of the test reads the environment.
        unsafe {
            for (name, value) in barrier_env() {
                std::env::set_var(name, value);
            }
            for name in ["DBUS_SESSION_BUS_ADDRESS", "WAYLAND_DISPLAY", "DISPLAY", "GDK_BACKEND"] {
                std::env::remove_var(name);
            }
            // the one thing kept between runs, in this one named place: the list of GStreamer's plugins
            std::env::set_var("GST_REGISTRY_1_0", shared.join("onda-tests-gst-registry"));
        }
        gst::init().unwrap();
        // the one way to let a card decode: by hand, to see what it does (see `card_decoder.rs`)
        if std::env::var_os("ONDA_TEST_CARD_DECODERS").is_none() {
            processor_decoders_only();
        }
    });
}

/// What a sink of the test received.
#[derive(Clone, Default)]
pub struct Capture(Arc<Mutex<Vec<Chunk>>>);

#[derive(Clone)]
pub struct Chunk {
    pub pts: Option<u64>,
    pub duration: Option<u64>,
    pub frames: usize,
    /// First channel, as signed 16-bit samples.
    pub left: Vec<i16>,
    /// Received while the sink was only prerolling: it was never played if the pipeline was flushed
    /// before it went on (as a real sink holds such a buffer and throws it away).
    pub held: bool,
}

pub const RATE: i32 = 44100;

impl Capture {
    pub fn chunks(&self) -> Vec<Chunk> {
        self.0.lock().unwrap().clone()
    }
    pub fn frames(&self) -> usize {
        self.chunks().iter().map(|c| c.frames).sum()
    }
    pub fn left(&self) -> Vec<i16> {
        self.chunks().into_iter().flat_map(|c| c.left).collect()
    }
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// A sink that keeps the samples (16-bit, two channels, 44.1 kHz, whatever the file was) and plays
/// them at the speed of the clock, as a real one would. Nothing is opened outside the process.
pub fn sink() -> (gst::Element, Capture) {
    let bin = gst::parse::bin_from_description(
        &format!(
            "capsfilter caps=audio/x-raw,format=S16LE,rate={RATE},channels=2,layout=interleaved ! fakesink name=keep sync=true "
        ),
        true,
    )
    .unwrap();
    let capture = Capture::default();
    let keep = capture.0.clone();
    let fake = bin.by_name("keep").unwrap();
    let pad_owner = fake.clone();
    // the time of each buffer on the pipeline's clock (its running time), so that a joint between
    // two tracks, where the time of the file starts again, can be told from a gap
    let segment: Arc<Mutex<Option<gst::FormattedSegment<gst::ClockTime>>>> = Arc::default();
    fake.static_pad("sink").unwrap().add_probe(
        gst::PadProbeType::BUFFER | gst::PadProbeType::EVENT_DOWNSTREAM | gst::PadProbeType::EVENT_FLUSH,
        move |_, info| {
            match &info.data {
                Some(gst::PadProbeData::Event(event)) => {
                    if let gst::EventView::Segment(s) = event.view() {
                        *segment.lock().unwrap() = s.segment().clone().downcast::<gst::ClockTime>().ok();
                    }
                    if matches!(event.view(), gst::EventView::FlushStop(_)) {
                        keep.lock().unwrap().retain(|chunk| !chunk.held);
                    }
                }
                Some(gst::PadProbeData::Buffer(buffer)) => {
                    let playing = pad_owner.current_state() == gst::State::Playing;
                    if playing {
                        keep.lock()
                            .unwrap()
                            .iter_mut()
                            .for_each(|chunk| chunk.held = false);
                    }
                    let map = buffer.map_readable().unwrap();
                    let left: Vec<i16> = map
                        .as_slice()
                        .chunks_exact(4)
                        .map(|frame| i16::from_le_bytes([frame[0], frame[1]]))
                        .collect();
                    let running = buffer
                        .pts()
                        .and_then(|pts| segment.lock().unwrap().as_ref()?.to_running_time(pts))
                        .map(|t| t.nseconds());
                    keep.lock().unwrap().push(Chunk {
                        pts: running,
                        duration: buffer.duration().map(|t| t.nseconds()),
                        frames: left.len(),
                        left,
                        held: !playing,
                    });
                }
                _ => {}
            }
            gst::PadProbeReturn::Ok
        },
    );
    (bin.upcast(), capture)
}

/// What a video sink of the test received: one entry per frame.
#[derive(Clone, Default)]
pub struct Frames(Arc<Mutex<Vec<Frame>>>);

#[derive(Clone, Debug)]
pub struct Frame {
    /// The time of the frame on the pipeline's clock.
    pub pts: Option<u64>,
    /// The time of the frame in the file.
    pub stream_time: Option<u64>,
    pub width: i32,
    pub height: i32,
    /// A fingerprint of the pixels, so that a moving picture can be told from a still one.
    pub fingerprint: u64,
}

impl Frames {
    pub fn all(&self) -> Vec<Frame> {
        self.0.lock().unwrap().clone()
    }
    pub fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// A video sink that keeps what it receives (small frames of RGB, at the speed of the clock).
pub fn video_sink() -> (gst::Element, Frames) {
    let bin = gst::parse::bin_from_description(
        "videoconvert ! videoscale ! capsfilter caps=video/x-raw,format=RGB,width=64,height=36 ! fakesink name=keep sync=true",
        true,
    )
    .unwrap();
    let frames = Frames::default();
    let keep = frames.0.clone();
    let fake = bin.by_name("keep").unwrap();
    let segment: Arc<Mutex<Option<gst::FormattedSegment<gst::ClockTime>>>> = Arc::default();
    fake.static_pad("sink").unwrap().add_probe(
        gst::PadProbeType::BUFFER | gst::PadProbeType::EVENT_DOWNSTREAM,
        move |pad, info| {
            match &info.data {
                Some(gst::PadProbeData::Event(event)) => {
                    if let gst::EventView::Segment(s) = event.view() {
                        *segment.lock().unwrap() = s.segment().clone().downcast::<gst::ClockTime>().ok();
                    }
                }
                Some(gst::PadProbeData::Buffer(buffer)) => {
                    use std::hash::{Hash, Hasher};
                    let map = buffer.map_readable().unwrap();
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    map.as_slice().hash(&mut hasher);
                    let size = pad
                        .current_caps()
                        .and_then(|caps| gstreamer_video::VideoInfo::from_caps(&caps).ok())
                        .map(|info| (info.width() as i32, info.height() as i32))
                        .unwrap_or_default();
                    let at = |pts: gst::ClockTime| {
                        let segment = segment.lock().unwrap();
                        let segment = segment.as_ref()?;
                        Some((
                            segment.to_running_time(pts)?.nseconds(),
                            segment.to_stream_time(pts)?.nseconds(),
                        ))
                    };
                    let times = buffer.pts().and_then(at);
                    keep.lock().unwrap().push(Frame {
                        pts: times.map(|t| t.0),
                        stream_time: times.map(|t| t.1),
                        width: size.0,
                        height: size.1,
                        fingerprint: hasher.finish(),
                    });
                }
                _ => {}
            }
            gst::PadProbeReturn::Ok
        },
    );
    (bin.upcast(), frames)
}

/// How a test video is made: the encoders and the muxer.
#[derive(Clone, Copy, Debug)]
pub struct VideoFormat {
    pub name: &'static str,
    pub extension: &'static str,
    pub video: &'static str,
    pub audio: &'static str,
    pub mux: &'static str,
}

/// The containers and codecs of the request that a video can be made in with the processor's
/// encoders. One whose encoder is missing is named by the test, never skipped.
pub const VIDEO_FORMATS: &[VideoFormat] = &[
    VideoFormat {
        name: "H.264 and AAC in MP4",
        extension: "mp4",
        video: "x264enc speed-preset=ultrafast key-int-max=5 ! h264parse",
        audio: "avenc_aac ! aacparse",
        mux: "mp4mux",
    },
    VideoFormat {
        name: "VP8 and Vorbis in WebM",
        extension: "webm",
        video: "vp8enc deadline=1 keyframe-max-dist=5",
        audio: "vorbisenc",
        mux: "webmmux",
    },
    VideoFormat {
        name: "VP9 and Opus in Matroska",
        extension: "mkv",
        video: "vp9enc deadline=1 keyframe-max-dist=5",
        audio: "opusenc",
        mux: "matroskamux",
    },
    VideoFormat {
        name: "Theora and Vorbis in Ogg",
        extension: "ogv",
        video: "theoraenc keyframe-force=5",
        audio: "vorbisenc",
        mux: "oggmux",
    },
    VideoFormat {
        name: "MPEG-4 and AAC in QuickTime",
        extension: "mov",
        video: "avenc_mpeg4 gop-size=5",
        audio: "avenc_aac ! aacparse",
        mux: "qtmux",
    },
    VideoFormat {
        name: "H.264 and AAC in MPEG-TS",
        extension: "ts",
        video: "x264enc speed-preset=ultrafast key-int-max=5 ! h264parse",
        audio: "avenc_aac ! aacparse",
        mux: "mpegtsmux",
    },
    VideoFormat {
        name: "MPEG-4 and MP3 in AVI",
        extension: "avi",
        video: "avenc_mpeg4 gop-size=5",
        audio: "lamemp3enc",
        mux: "avimux",
    },
];

pub const VIDEO_WIDTH: i32 = 320;
pub const VIDEO_HEIGHT: i32 = 180;
pub const VIDEO_FPS: i32 = 10;

/// Makes a moving test pattern (a ball) of `seconds`, with a tone when `with_sound`, in `format` at
/// `path`. The error says which encoder or muxer this machine lacks.
pub fn try_make_video(
    path: &Path,
    format: VideoFormat,
    seconds: f64,
    with_sound: bool,
) -> Result<(), String> {
    let frames = (seconds * VIDEO_FPS as f64).round() as u32;
    let source = format!(
        "videotestsrc pattern=ball num-buffers={frames} ! video/x-raw,width={VIDEO_WIDTH},height={VIDEO_HEIGHT},framerate={VIDEO_FPS}/1"
    );
    try_make_video_from(path, format, seconds, with_sound, &source)
}

/// The same, with the picture made by `source`: a chain that ends in raw video at `VIDEO_FPS` frames
/// a second and ends the stream after `seconds`.
pub fn try_make_video_from(
    path: &Path,
    format: VideoFormat,
    seconds: f64,
    with_sound: bool,
    source: &str,
) -> Result<(), String> {
    let buffers = (seconds * 44100.0 / 1024.0).ceil() as u32;
    let sound = if with_sound {
        format!(
            "audiotestsrc wave=sine freq=440 volume=0.5 num-buffers={buffers} samplesperbuffer=1024 ! audio/x-raw,channels=2 ! audioconvert ! audioresample ! {} ! queue ! mux.",
            format.audio
        )
    } else {
        String::new()
    };
    let description = format!(
        "{} name=mux ! filesink location=\"{}\" {source} ! videoconvert ! video/x-raw,format=I420 ! {} ! queue ! mux. {sound}",
        format.mux,
        path.display(),
        format.video
    );
    let pipeline = gst::parse::launch(&description).map_err(|error| error.to_string())?;
    pipeline
        .set_state(gst::State::Playing)
        .map_err(|error| error.to_string())?;
    let bus = pipeline.bus().unwrap();
    let message = bus.timed_pop_filtered(
        gst::ClockTime::from_seconds(60),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    );
    let _ = pipeline.set_state(gst::State::Null);
    match message.as_ref().map(|message| message.view()) {
        Some(gst::MessageView::Eos(_)) => Ok(()),
        Some(gst::MessageView::Error(error)) => Err(error.error().to_string()),
        _ => Err("the file was not made in time".to_owned()),
    }
}

pub fn make_video(path: &Path, format: VideoFormat, seconds: f64, with_sound: bool) {
    try_make_video(path, format, seconds, with_sound)
        .unwrap_or_else(|error| panic!("{}: {error}", format.name));
}

/// Runs `context` until `done` says so, or panics after `seconds`.
pub fn wait(context: &glib::MainContext, seconds: u64, what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(seconds);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for: {what}");
        context.iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A WAV file of 16-bit samples, written by hand (two equal channels).
pub fn write_wav(path: &Path, rate: u32, samples: &[i16]) {
    let data_len = (samples.len() * 4) as u32;
    let mut bytes = Vec::new();
    bytes.extend(b"RIFF");
    bytes.extend((36 + data_len).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 4).to_le_bytes());
    bytes.extend(4u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(data_len.to_le_bytes());
    for sample in samples {
        bytes.extend(sample.to_le_bytes());
        bytes.extend(sample.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

/// How a test file is made: the encoder chain and the muxer after it.
#[derive(Clone, Copy, Debug)]
pub struct Format {
    pub name: &'static str,
    pub extension: &'static str,
    pub chain: &'static str,
    pub rate: i32,
}

/// The formats of the request that a file can be made in here. A format whose encoder is missing is
/// named by the test that asks for it, never skipped.
pub const FORMATS: &[Format] = &[
    Format {
        name: "FLAC",
        extension: "flac",
        chain: "flacenc",
        rate: 44100,
    },
    Format {
        name: "WAV",
        extension: "wav",
        chain: "wavenc",
        rate: 44100,
    },
    Format {
        name: "MP3",
        extension: "mp3",
        chain: "lamemp3enc ! id3v2mux",
        rate: 44100,
    },
    Format {
        name: "Vorbis in Ogg",
        extension: "ogg",
        chain: "vorbisenc ! oggmux",
        rate: 44100,
    },
    Format {
        name: "Opus in Ogg",
        extension: "opus",
        chain: "opusenc ! oggmux",
        rate: 48000,
    },
    Format {
        name: "ALAC in MP4",
        extension: "m4a",
        chain: "avenc_alac ! mp4mux",
        rate: 44100,
    },
    Format {
        name: "AAC in MP4",
        extension: "aac.m4a",
        chain: "avenc_aac ! mp4mux",
        rate: 44100,
    },
];

/// Makes a tone of `seconds` in `format` at `path`, with `tags` (`title=..,artist=..`).
pub fn make_tone(path: &Path, format: Format, seconds: f64, frequency: u32, tags: &str) {
    let buffers = (seconds * format.rate as f64 / 1024.0).ceil() as u32;
    let inject = if tags.is_empty() {
        String::new()
    } else {
        format!("taginject tags=\"{tags}\" ! ")
    };
    let description = format!(
        "audiotestsrc wave=sine freq={frequency} volume=0.5 num-buffers={buffers} samplesperbuffer=1024 ! audio/x-raw,rate={},channels=2 ! audioconvert ! {inject}{} ! filesink location=\"{}\"",
        format.rate,
        format.chain,
        path.display()
    );
    run_to_end(&description);
}

pub fn run_to_end(description: &str) {
    let pipeline = gst::parse::launch(description).unwrap_or_else(|e| panic!("{description}: {e}"));
    pipeline.set_state(gst::State::Playing).unwrap();
    let bus = pipeline.bus().unwrap();
    let message = bus
        .timed_pop_filtered(
            gst::ClockTime::from_seconds(30),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        )
        .expect("the file is made in time");
    pipeline.set_state(gst::State::Null).unwrap();
    if let gst::MessageView::Error(error) = message.view() {
        panic!("{description}: {}", error.error());
    }
}

pub fn temp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

pub fn path_in(dir: &tempfile::TempDir, name: &str) -> PathBuf {
    dir.path().join(name)
}

/// A private display of GTK's own (Broadway), on the loopback only, ended by its number.
pub struct Broadway {
    child: std::process::Child,
    pub display: String,
    /// The port of its web side, one the system gave: two runs of the suite at once never meet.
    pub port: u16,
}

impl Broadway {
    /// `number` is the display (`:number`), which is only a name in this process's private runtime
    /// folder; the port is a free one on the loopback, asked of the system.
    pub fn start(number: u32) -> Self {
        let socket = runtime_folder().join(format!("broadway{}.socket", number + 1));
        private_root::assert_socket_fits(&socket);
        for _ in 0..20 {
            let port = std::net::TcpListener::bind(("127.0.0.1", 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let mut child = std::process::Command::new("gtk4-broadwayd")
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .envs(barrier_env())
                .args([
                    "--address",
                    "127.0.0.1",
                    "--port",
                    &port.to_string(),
                    &format!(":{number}"),
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn_tied()
                .expect("gtk4-broadwayd starts");
            // ready when its socket is there; if it ended first, the port was taken in between
            let end = Instant::now() + Duration::from_secs(10);
            while !socket.exists() && child.try_wait().unwrap().is_none() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            if child.try_wait().unwrap().is_none() && socket.exists() {
                return Self {
                    child,
                    display: format!(":{number}"),
                    port,
                };
            }
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&socket);
        }
        panic!("gtk4-broadwayd did not start on any of 20 free ports");
    }

    /// Points this process's GTK at it. Called before GTK starts.
    pub fn use_in_this_process(&self) {
        // SAFETY: before GTK starts; the only other thread of the helpers (the one that starts
        // services) is idle and reads no variable.
        unsafe {
            std::env::set_var("GDK_BACKEND", "broadway");
            std::env::set_var("BROADWAY_DISPLAY", &self.display);
        }
    }
}

impl Drop for Broadway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A real program a test started, ended by its number when this is dropped.
pub struct Running(std::process::Child);

impl Running {
    /// The one place a test starts the program.
    pub fn start(command: &mut std::process::Command) -> Self {
        Self(command.spawn_tied().expect("the program starts"))
    }
}

impl std::ops::Deref for Running {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Running {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A private D-Bus bus: a `dbus-daemon` of its own, with no service activation, that nothing of the
/// owner's session can reach. Gone when this is dropped.
pub struct Bus {
    daemon: std::process::Child,
    pub address: String,
    dir: PathBuf,
}

impl Bus {
    pub fn start(name: &str) -> Self {
        let dir = private_root::socket_folder();
        private_root::assert_socket_fits(&dir.join("bus"));
        let config = dir.join(format!("{name}.conf"));
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}/bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>"#,
                dir.display()
            ),
        )
        .unwrap();
        let mut daemon = std::process::Command::new("dbus-daemon")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(barrier_env())
            .arg("--nofork")
            .arg("--print-address=1")
            .arg(format!("--config-file={}", config.display()))
            .stdout(std::process::Stdio::piped())
            .spawn_tied()
            .expect("dbus-daemon is installed");
        let mut address = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(daemon.stdout.take().unwrap()),
            &mut address,
        )
        .unwrap();
        Self {
            daemon,
            address: address.trim().to_owned(),
            dir,
        }
    }

    pub fn connect(&self) -> gio::DBusConnection {
        gio::DBusConnection::for_address_sync(
            &self.address,
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
            None::<&gio::Cancellable>,
        )
        .unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Lets `context` run for `milliseconds`: the window draws, the timers fire.
pub fn pump(context: &glib::MainContext, milliseconds: u64) {
    let end = Instant::now() + Duration::from_millis(milliseconds);
    while Instant::now() < end {
        while context.iteration(false) {}
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Makes a window as narrow as `width`, as a person does by dragging its edge: what the window
/// folds (the side bar, the bar's second row) lowers the least it can be, so it is asked again.
pub fn narrow_to(window: &gtk::ApplicationWindow, context: &glib::MainContext, width: i32) {
    use gtk::prelude::*;
    for step in 0..14 {
        window.set_default_size(width - step, 700);
        pump(context, 600);
        if window.width() <= width + 40 {
            return;
        }
    }
}

/// What a person does to turn the exclusive mode on: chooses it among the output modes of the settings.
pub fn choose_exclusive(ui: &koema_onda::ui::Ui) {
    use gtk::prelude::*;
    ui.settings.exclusive.set_active(true);
}

/// What a person does to go back to the shared mode: chooses it among the output modes of the settings.
pub fn choose_shared(ui: &koema_onda::ui::Ui) {
    use gtk::prelude::*;
    ui.settings.shared.set_active(true);
}

/// The middle of the transport is the middle of the bar, to the pixel. The bar follows a change of width
/// within a tenth of a second or so, so this waits (up to three seconds) for it before it judges.
pub fn assert_centred(bar: &koema_onda::ui::Bar, what: &str) {
    use gtk::prelude::*;
    let off = || {
        let bounds = bar.transport.root.compute_bounds(&bar.root)?;
        let middle = f64::from(bounds.x() + bounds.width() / 2.0);
        Some((middle, f64::from(bar.root.width()) / 2.0, bounds))
    };
    for _ in 0..30 {
        if off().is_some_and(|(middle, wanted, _)| (middle - wanted).abs() <= 1.0 && bar.root.width() > 0) {
            break;
        }
        pump(&glib::MainContext::default(), 100);
    }
    let (middle, wanted, bounds) =
        off().unwrap_or_else(|| panic!("{what}: the transport has a place in the bar"));
    assert!(bar.root.width() > 0, "{what}: the bar is on the screen");
    assert!(
        (middle - wanted).abs() <= 1.0,
        "{what}: the transport's middle is at {middle}, the bar's at {wanted} (bar {} wide, transport {} wide; the track from {:?}, the small window button at {:?}, volume button shown {}, words shown {})",
        bar.root.width(),
        bounds.width(),
        bar.open_now.compute_bounds(&bar.root),
        bar.mini.compute_bounds(&bar.root),
        bar.volume_button.is_mapped(),
        bar.title.is_mapped()
    );
}

/// A file whose reading stands still while this lives, as one of a network folder that stopped (up to 45 s, the
/// system's limit): whoever opens it waits for the lease held here. No network, and nothing of it is in the program.
pub struct Held(std::fs::File);

unsafe extern "C" {
    fn fcntl(file: i32, command: i32, ...) -> i32;
}

impl Held {
    const SETSIG: i32 = 10;
    const SETLEASE: i32 = 1024;
    const GETLEASE: i32 = 1025;
    const WRITE: i32 = 1;
    /// A signal that does nothing by itself: the usual one of a lease ends the test.
    const SIGURG: i32 = 23;

    pub fn new(path: &Path) -> Self {
        use std::os::fd::AsRawFd;
        let file = std::fs::File::open(path).unwrap();
        // SAFETY: the descriptor is open, and these commands take a whole number
        let held = unsafe {
            fcntl(file.as_raw_fd(), Self::SETSIG, Self::SIGURG) == 0
                && fcntl(file.as_raw_fd(), Self::SETLEASE, Self::WRITE) == 0
        };
        assert!(held, "no lease: {}", std::io::Error::last_os_error());
        Self(file)
    }

    /// Whether someone stands still at it.
    pub fn is_waited_for(&self) -> bool {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor is open, and this command takes nothing
        let lease = unsafe { fcntl(self.0.as_raw_fd(), Self::GETLEASE) };
        lease != Self::WRITE
    }
}

/// Opens `paths` and waits until they are in the Fila.
pub fn open(opener: &koema_onda::opener::Opener, paths: &[PathBuf]) -> koema_onda::opener::Opened {
    let told = std::rc::Rc::new(std::cell::Cell::new(None));
    let tell = told.clone();
    opener.open(paths, false, move |opened| tell.set(Some(opened)));
    let context = glib::MainContext::ref_thread_default();
    wait(&context, 20, "what was opened is in the Fila", || {
        !opener.is_opening()
    });
    told.take().unwrap()
}

/// Waits until what the window was asked to open is in the Fila.
pub fn wait_opened(ui: &koema_onda::ui::Ui) {
    let context = glib::MainContext::ref_thread_default();
    wait(&context, 20, "what was opened is in the Fila", || {
        !ui.is_opening()
    });
}
