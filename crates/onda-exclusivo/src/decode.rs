//! Decoding with GStreamer: only decoding. No converter, no resampler and no volume is ever
//! put in the chain; planar sound is interleaved here, which changes no value.

use crate::format::{FileFormat, Sample};
use crate::seek::{Landing, Seeking, frame_of, time_of};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_audio as gst_audio;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

/// Codecs that lose nothing.
const LOSSLESS: [&str; 5] = [
    "audio/x-flac",
    "audio/x-alac",
    "audio/x-wavpack",
    "audio/x-ape",
    "audio/x-tta",
];
/// Wrappers around the sound: they say nothing about loss.
const CONTAINERS: [&str; 8] = [
    "audio/x-wav",
    "audio/x-aiff",
    "application/ogg",
    "audio/ogg",
    "application/x-id3",
    "audio/x-m4a",
    "video/quicktime",
    "audio/x-raw",
];

/// A file being decoded, prerolled: its format is known and the first samples are ready.
pub struct Decoder {
    pipeline: Stopping,
    sink: gst_app::AppSink,
    format: FileFormat,
    big_endian: bool,
    lossless: bool,
    seeking: Seeking,
    /// A seek went past the end: there is no more sound.
    finished: bool,
}

impl Decoder {
    /// Opens a file and decodes until the format is known.
    pub fn open(path: &Path) -> Result<Decoder, String> {
        // DSD is never decoded to PCM here: it goes to the device as DSD, or it is refused.
        if crate::dsd::kind_of(path).is_some() {
            return Err("a DSD file is not decoded to PCM".into());
        }
        init().map_err(|e| e.to_string())?;
        let pipeline = Stopping(gst::Pipeline::new());
        let asked = Arc::new(Mutex::new(path.to_string_lossy().into_owned()));
        let opening = tell_whole(pipeline.upcast_ref(), asked);
        let src = gst::ElementFactory::make("filesrc")
            .property("location", path.to_string_lossy().as_ref())
            .build()
            .map_err(|e| e.to_string())?;
        let decodebin = gst::ElementFactory::make("decodebin")
            .build()
            .map_err(|e| e.to_string())?;
        let sink = gst_app::AppSink::builder()
            .caps(&gst::Caps::builder("audio/x-raw").build())
            .sync(false)
            .max_buffers(4)
            .build();
        pipeline
            .add_many([&src, &decodebin, sink.upcast_ref()])
            .map_err(|e| e.to_string())?;
        src.link(&decodebin).map_err(|e| e.to_string())?;
        hold_early_sound(&decodebin);

        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen_in = seen.clone();
        decodebin.connect("autoplug-continue", false, move |args| {
            if let Ok(caps) = args[2].get::<gst::Caps>() {
                if let Some(s) = caps.structure(0) {
                    seen_in.lock().unwrap().push(s.name().to_string());
                }
            }
            Some(true.to_value())
        });
        let sink_pad = sink.static_pad("sink").unwrap();
        decodebin.connect_pad_added(move |_, pad| {
            if !sink_pad.is_linked() {
                let _ = pad.link(&sink_pad);
            }
        });

        opening
            .open(pipeline.upcast_ref(), gst::State::Paused)
            .map_err(|_| bus_error(&pipeline, "cannot start"))?;
        // A file that is not sound raises an error on the bus and never prerolls: look at both.
        let started = std::time::Instant::now();
        let preroll = loop {
            if let Some(s) = sink.try_pull_preroll(gst::ClockTime::from_mseconds(50)) {
                break s;
            }
            let failed = bus_error(&pipeline, "");
            if !failed.is_empty() || sink.is_eos() || started.elapsed() > std::time::Duration::from_secs(30) {
                return Err(if failed.is_empty() {
                    "no sound in the file".into()
                } else {
                    failed
                });
            }
        };
        let (format, big_endian) = format_of(&preroll)?;
        let seen = seen.lock().unwrap();
        // DSD inside another wrapper would be turned into PCM by a decoder: refuse it.
        if seen.iter().any(|n| n == "audio/x-dsd") {
            return Err("a DSD file is not decoded to PCM".into());
        }
        // Fails closed: nothing seen is "not known", so not lossless; every name must be a lossless
        // codec or a wrapper, so a lossy codec inside any wrapper is always caught by its own name.
        let mut lossless = !seen.is_empty()
            && seen
                .iter()
                .all(|n| LOSSLESS.contains(&n.as_str()) || CONTAINERS.contains(&n.as_str()));
        if lossless && seen.iter().any(|n| n == "audio/x-wavpack") {
            // WavPack's hybrid mode loses without its correction file, which is never read here.
            let mut header = [0u8; 32];
            let read =
                std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut header));
            lossless = read.is_ok() && wavpack_hybrid(&header) == Some(false);
        }
        drop(seen);
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|_| bus_error(&pipeline, "cannot play"))?;
        Ok(Decoder {
            pipeline,
            sink,
            format,
            big_endian,
            lossless,
            seeking: Seeking::default(),
            finished: false,
        })
    }

    pub fn format(&self) -> FileFormat {
        self.format
    }

    /// Whether the codec loses nothing (a raw file or a lossless codec).
    pub fn lossless(&self) -> bool {
        self.lossless
    }

    /// Whether the source can be moved at all (a pipe cannot): asked of GStreamer, it changes nothing.
    pub fn seekable(&self) -> bool {
        crate::seek::seekable(&self.pipeline)
    }

    /// Moves to a frame of the file; the next chunk starts exactly there. Where the decoder can
    /// only land before it, what comes before the frame is dropped. A frame past the end ends the
    /// sound: the next chunk is `None`. The length a file claims may be short (two MP3 files joined), so a
    /// frame well past it is counted from the start of the file, which takes as long as decoding up to it.
    pub fn seek(&mut self, frame: u64) -> Result<(), String> {
        let rate = self.format.rate as u64;
        self.finished = false;
        let total = self
            .pipeline
            .query_duration::<gst::ClockTime>()
            .map(|d| frame_of(d, rate));
        // a tenth of a second: what rounding may leave of the end itself is the end, at once
        if total.is_some_and(|t| (t..t + rate / 10).contains(&frame)) {
            self.finished = true;
            return Ok(());
        }
        self.seeking = Seeking::to(frame);
        if total.is_some_and(|t| frame >= t) {
            return self.rewind();
        }
        let flags = gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE;
        if self.pipeline.seek_simple(flags, time_of(frame, rate)).is_err() {
            // Past the end for a reader that does not know its length.
            if total.is_none() {
                self.finished = true;
                self.seeking = Seeking::default();
                return Ok(());
            }
            return Err("the file cannot be sought".into());
        }
        Ok(())
    }

    /// Back to the first frame, for a decoder that landed after the frame asked for.
    fn rewind(&mut self) -> Result<(), String> {
        self.pipeline
            .seek_simple(
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::ClockTime::ZERO,
            )
            .map_err(|_| "the file cannot be sought".to_string())?;
        self.seeking.from_start();
        Ok(())
    }

    /// The next decoded frames, interleaved, in the file format; `None` at the end of the file. After a
    /// seek, what comes before the frame asked for is an empty piece: the caller can stop in between.
    pub fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        if self.finished {
            return Ok(None);
        }
        loop {
            let sample = match self.sink.pull_sample() {
                Ok(s) => s,
                Err(_) if self.sink.is_eos() => return Ok(None),
                Err(_) => return Err(bus_error(&self.pipeline, "decoding stopped")),
            };
            if format_of(&sample)? != (self.format, self.big_endian) {
                return Err("the format changed in the middle of the file".into());
            }
            let at = sample
                .buffer()
                .and_then(|b| b.pts())
                .map(|t| frame_of(t, self.format.rate as u64));
            let mut bytes = interleaved(&sample)?;
            if self.big_endian {
                // Only the order of the bytes of each sample turns; no value changes.
                bytes
                    .chunks_exact_mut(self.format.sample.bytes())
                    .for_each(|s| s.reverse());
            }
            let frame_bytes = self.format.sample.bytes() * self.format.channels as usize;
            match self.seeking.filter(at, bytes, frame_bytes)? {
                Landing::Chunk(bytes) => return Ok(Some(bytes)),
                Landing::Before => return Ok(Some(Vec::new())),
                Landing::Rewind => self.rewind()?,
            }
        }
    }
}

/// A pipeline that is stopped when it is let go of, however that comes: left running, it would keep its
/// threads and the file open for as long as the program lives.
struct Stopping(gst::Pipeline);

impl std::ops::Deref for Stopping {
    type Target = gst::Pipeline;
    fn deref(&self) -> &gst::Pipeline {
        &self.0
    }
}

impl Drop for Stopping {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

/// The addresses a source may serve: the files, and what a program hands over itself (it opens nothing).
const LOCAL: [&str; 2] = ["appsrc", "file"];

/// Takes an element out of the registry when it reaches the network, or opens what is no file.
fn keep_out(registry: &gst::Registry, feature: &gst::PluginFeature) {
    let Some(factory) = feature.downcast_ref::<gst::ElementFactory>() else {
        return;
    };
    let class = factory.klass();
    // the class alone does not say it: a source of RTMP is a plain `Source`
    let opens = factory.uri_protocols();
    let far = factory.uri_type() == gst::URIType::Src && opens.iter().any(|kind| !LOCAL.contains(&&**kind));
    if far || class.contains("Network") || class.contains("Adaptive") {
        registry.remove_feature(factory);
    }
}

/// Starts GStreamer without what reaches the network. A file with the name of a song may be the text of a stream,
/// or point elsewhere in some other way, and its addresses would be asked for as soon as it is read: Onda plays
/// what is here and makes no network request. This comes before any pipeline, in the place of `gst::init`.
pub fn init() -> Result<(), glib::Error> {
    gst::init()?;
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let registry = gst::Registry::get();
        // a plugin puts all its elements back when it is loaded, for any one of them
        registry.connect_feature_added(keep_out);
        for feature in registry.features(gst::ElementFactory::static_type()) {
            keep_out(&registry, &feature);
        }
    });
    Ok(())
}

/// How long the thread of a reader waits for the two that let it begin. They take some microseconds of work, on a
/// processor that others may hold meanwhile: this is only for one that never comes.
const GUARD: std::time::Duration = std::time::Duration::from_secs(3);

/// What an opening still has to do before its readers work.
struct Unready {
    /// `set_state` did not return yet to who opens the file. So it is before [`Opening::open`] too: when the first
    /// file is opened by another way, it starts late, and is seen, where it would lose what the file has wrong without a word.
    opening: bool,
    /// The `decodebin`s still connecting a reader to the file, by address.
    connecting: Vec<usize>,
}

impl Default for Unready {
    fn default() -> Self {
        Self {
            opening: true,
            connecting: Vec::new(),
        }
    }
}

/// How a pipeline that `tell_whole` prepared is opened.
#[derive(Clone, Default)]
pub struct Opening {
    /// The file or its address, as the program asked for it.
    asked: Arc<Mutex<String>>,
    refused: Arc<AtomicBool>,
    unready: Arc<(Mutex<Unready>, Condvar)>,
}

impl Opening {
    /// Whether the file pointed at another, which was not opened.
    pub fn refused(&self) -> bool {
        self.refused.load(Ordering::Relaxed)
    }

    /// Opens the file: `set_state`, from nothing. What the file has wrong is told only after it returns: told before,
    /// it may lock this thread and the reader's for good.
    pub fn open(
        &self,
        pipeline: &gst::Element,
        state: gst::State,
    ) -> Result<gst::StateChangeSuccess, gst::StateChangeError> {
        self.change(|unready| unready.opening = true);
        let answer = pipeline.set_state(state);
        self.change(|unready| unready.opening = false);
        answer
    }

    fn change(&self, what: impl FnOnce(&mut Unready)) {
        what(&mut self.unready.0.lock().unwrap_or_else(|error| error.into_inner()));
        self.unready.1.notify_all();
    }

    /// Holds the thread of a reader, which is this one, until the file is open and it is connected.
    fn wait(&self, bin: Option<usize>) {
        let unready = self.unready.0.lock().unwrap_or_else(|error| error.into_inner());
        let (unready, waited) = self
            .unready
            .1
            .wait_timeout_while(unready, GUARD, |unready| {
                unready.opening || bin.is_some_and(|bin| unready.connecting.contains(&bin))
            })
            .unwrap_or_else(|error| error.into_inner());
        if waited.timed_out() {
            let what = if unready.opening { "opened" } else { "connected" };
            drop(unready);
            let file = self.asked.lock().map(|asked| asked.clone()).unwrap_or_default();
            // (GStreamer calls this: with nobody to read the line, `eprintln!` would end the program)
            let _ = writeln!(
                std::io::stderr(),
                "onda: a file is read before it is {what}, after {GUARD:?}: {file}"
            );
        }
    }
}

/// Has what a file has wrong told whole, by a `pipeline` that opens it with `decodebin`, which keeps no error of a
/// reader it is still connecting: nothing more would ever be told. So the thread of each reader waits, when it begins,
/// until it is connected and the file is open. The one that finds out what the file is connects the reader itself, and
/// waits only for the file to be open. It is called before `decodebin` is in the pipeline.
///
/// (This takes the one handler that the bus of the pipeline has: another one set later undoes it, and says nothing.)
fn tell_whole(pipeline: &gst::Element, asked: Arc<Mutex<String>>) -> Opening {
    let opening = Opening {
        asked,
        ..Opening::default()
    };
    let connecting = opening.clone();
    pipeline.connect("deep-element-added", false, move |args| {
        let bin = args[1].get::<gst::Object>().ok()?.as_ptr() as usize;
        let element = args[2].get::<gst::Element>().ok()?;
        if element.factory()?.name() == "typefind" {
            connecting.change(|unready| unready.connecting.push(bin));
            let connecting = connecting.clone();
            // (after `decodebin`, which connects the reader when it hears this)
            element.connect("have-type", true, move |_| {
                connecting.change(|unready| unready.connecting.retain(|other| *other != bin));
                None
            });
        }
        None
    });
    let hears = opening.clone();
    if let Some(bus) = pipeline.bus() {
        bus.set_sync_handler(move |_, message| {
            match message.view() {
                gst::MessageView::Element(element)
                    if element.structure().is_some_and(|said| said.name() == "redirect") =>
                {
                    hears.refused.store(true, Ordering::Relaxed);
                    stop_reading(message);
                }
                // told in the new thread, before it works. That of a device is waited for by `set_state` itself
                gst::MessageView::StreamStatus(status) => {
                    let (what, owner) = status.get();
                    let factory = owner.factory().filter(|_| what == gst::StreamStatusType::Enter);
                    if let Some(factory) = factory {
                        if factory.name() == "typefind" {
                            hears.wait(None);
                        } else if factory.has_type(gst::ElementFactoryType::DECODABLE) {
                            hears.wait(owner.parent().map(|bin| bin.as_ptr() as usize));
                        }
                    }
                }
                _ => {}
            }
            gst::BusSyncReply::Pass
        });
    }
    opening
}

/// A film whose sound is not in its file is read no further, and that is its error. (It is told in the reader's own
/// thread, before it goes on.)
fn stop_reading(message: &gst::Message) {
    let Some(reader) = message.src().and_then(|src| src.downcast_ref::<gst::Element>()) else {
        return;
    };
    if let Some(pad) = reader.static_pad("sink") {
        let _ = pad.pause_task();
    }
    gst::element_error!(reader, gst::StreamError::Demux, ("the sound is not in this file"));
}

/// Makes a `playbin` open only the file that was `asked` for. A film may hold the address of another in the place
/// of its own sound, and `playbin` goes on to it by itself, whatever it is: another song, a pipe that nobody
/// writes to (which stops the program for good). Its source loses the file before it opens it. What the file has wrong is
/// told as `tell_whole` says.
pub fn open_only(playbin: &gst::Element, asked: Arc<Mutex<String>>) -> Opening {
    let opening = tell_whole(playbin, asked.clone());
    let told = opening.refused.clone();
    playbin.connect("source-setup", false, move |args| {
        let source = args[1].get::<gst::Element>().ok()?;
        // the file, and not its address, which has more than one spelling
        let file = |source: &gst::Element| {
            let uri = source.dynamic_cast_ref::<gst::URIHandler>()?.uri()?;
            glib::filename_from_uri(&uri).ok().map(|(file, _)| file)
        };
        // the name asked for as a source has it (without its `../`): from a source that is never opened
        let asked = asked.lock().ok()?.clone();
        let asked = gst::Element::make_from_uri(gst::URIType::Src, &asked, None).ok();
        let opens = file(&source);
        if opens.is_none() || opens != asked.as_ref().and_then(file) {
            told.store(true, Ordering::Relaxed);
            if source.has_property("location") {
                source.set_property("location", None::<&str>);
            } else {
                // (told by the bin: its source is not in it yet, and nobody would hear it)
                gst::element_error!(
                    args[0].get::<gst::Element>().ok()?,
                    gst::ResourceError::OpenRead,
                    ("not the file that was asked for")
                );
            }
        }
        None
    });
    opening
}

/// Keeps the first sound of a file from being lost inside `bin`, a `decodebin` or a `playbin`.
///
/// `decodebin` starts a reader and only then gets its pad ready. A reader that gives raw sound and
/// nothing else (AIFF) runs in a thread of its own meanwhile, and sound given before the pad is ready finds
/// nobody: the reader stops for good, and the error may not even be told. Here that sound waits for the pad, and so
/// does the end of a file that has none.
pub fn hold_early_sound(bin: &gst::Element) {
    bin.connect("deep-element-added", false, |args| {
        let element = args[2].get::<gst::Element>().ok()?;
        let kinds = gst::ElementFactoryType::DEMUXER | gst::ElementFactoryType::PARSER;
        let pad = element.static_pad("src")?;
        let caps = pad.pad_template_caps();
        // a reader that may give anything (of tags, for one) lists nothing: its pad is not ready until
        // its sound is looked at, so that sound must not wait
        let gives_raw = !caps.is_any() && caps.iter().all(|caps| caps.name() == "audio/x-raw");
        if !element.factory()?.has_type(kinds) || !gives_raw {
            return None;
        }
        let decodebin = element.parent()?.downcast::<gst::Element>().ok()?;
        let given =
            gst::PadProbeType::BLOCK | gst::PadProbeType::BUFFER | gst::PadProbeType::EVENT_DOWNSTREAM;
        let probe = pad.add_probe(given, |_, info| match &info.data {
            Some(gst::PadProbeData::Event(event)) if event.type_() != gst::EventType::Eos => {
                gst::PadProbeReturn::Pass
            }
            _ => gst::PadProbeReturn::Ok,
        })?;
        // a `decodebin` outlives the reader, in a `playbin`: once done, nothing of this stays in it
        let waiting: Arc<Mutex<Option<glib::SignalHandlerId>>> = Arc::default();
        let done = waiting.clone();
        let held = Mutex::new(Some((pad, probe)));
        let handler = decodebin.connect_pad_added(move |decodebin, _| {
            if let Some((pad, probe)) = held.lock().unwrap().take() {
                pad.remove_probe(probe);
            }
            if let Some(handler) = done.lock().unwrap().take() {
                decodebin.disconnect(handler);
            }
        });
        *waiting.lock().unwrap() = Some(handler);
        None
    });
}

/// The names of the elements in a decoding chain of a file, for tests that prove that nothing
/// that changes sound is in it.
pub fn decoder_elements(path: &Path) -> Result<Vec<String>, String> {
    let d = Decoder::open(path)?;
    let mut names = Vec::new();
    let mut it = d.pipeline.iterate_recurse();
    while let Ok(Some(e)) = it.next() {
        if let Some(f) = e.factory() {
            names.push(f.name().to_string());
        }
    }
    Ok(names)
}

fn bus_error(pipeline: &gst::Pipeline, fallback: &str) -> String {
    let bus = pipeline.bus().unwrap();
    while let Some(msg) = bus.pop_filtered(&[gst::MessageType::Error]) {
        if let gst::MessageView::Error(e) = msg.view() {
            return e.error().to_string();
        }
    }
    fallback.to_string()
}

/// The format of a sample, and whether its integers are big endian.
fn format_of(sample: &gst::Sample) -> Result<(FileFormat, bool), String> {
    format_of_caps(sample.caps().ok_or("a sample without a format")?)
}

/// The format the decoder hands, as its caps say it: the same reading the player makes of a file,
/// for a program that has the caps of a stream it has not played.
pub fn format_of_caps(caps: &gst::CapsRef) -> Result<(FileFormat, bool), String> {
    let info = gst_audio::AudioInfo::from_caps(caps).map_err(|e| e.to_string())?;
    use gst_audio::AudioFormat as F;
    let (s, big) = match info.format() {
        F::S16le => (Sample::S16, false),
        F::S24le => (Sample::S24, false),
        F::S2432le => (Sample::S24In32, false),
        F::S32le => (Sample::S32, false),
        F::S16be => (Sample::S16, true),
        F::S24be => (Sample::S24, true),
        F::S2432be => (Sample::S24In32, true),
        F::S32be => (Sample::S32, true),
        F::F32le => (Sample::F32, false),
        F::F64le => (Sample::F64, false),
        F::S8 | F::U8 => return Err("8-bit sound: Onda does not play 8 bits".into()),
        other => return Err(format!("a sample format Onda does not play: {other:?}")),
    };
    Ok((
        FileFormat {
            sample: s,
            rate: info.rate(),
            channels: info.channels(),
        },
        big,
    ))
}

/// The samples of a buffer as interleaved bytes, whatever the layout.
fn interleaved(sample: &gst::Sample) -> Result<Vec<u8>, String> {
    let caps = sample.caps().ok_or("a sample without a format")?;
    let info = gst_audio::AudioInfo::from_caps(caps).map_err(|e| e.to_string())?;
    let buffer = sample.buffer_owned().ok_or("a sample without data")?;
    let audio =
        gst_audio::AudioBuffer::from_buffer_readable(buffer, &info).map_err(|_| "unreadable audio")?;
    if info.layout() == gst_audio::AudioLayout::Interleaved {
        return Ok(audio.plane_data(0).map_err(|e| e.to_string())?.to_vec());
    }
    let width = info.width() as usize / 8;
    let channels = info.channels() as usize;
    let frames = audio.n_samples();
    let planes: Vec<&[u8]> = (0..channels)
        .map(|c| audio.plane_data(c as u32).unwrap())
        .collect();
    let mut out = Vec::with_capacity(frames * channels * width);
    for f in 0..frames {
        for p in &planes {
            out.extend_from_slice(&p[f * width..(f + 1) * width]);
        }
    }
    Ok(out)
}

/// Reads the first block header of a WavPack file (32 bytes, "wvpk"): `Some(true)` if the hybrid
/// bit of its flags is set (it loses without the correction file), `None` if it is not that header.
pub(crate) fn wavpack_hybrid(header: &[u8; 32]) -> Option<bool> {
    if &header[..4] != b"wvpk" {
        return None;
    }
    let flags = u32::from_le_bytes([header[24], header[25], header[26], header[27]]);
    Some(flags & 0x8 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hybrid_bit_of_a_block_header() {
        let mut h = [0u8; 32];
        assert_eq!(wavpack_hybrid(&h), None);
        h[..4].copy_from_slice(b"wvpk");
        assert_eq!(wavpack_hybrid(&h), Some(false));
        h[24] = 0x8;
        assert_eq!(wavpack_hybrid(&h), Some(true));
        h[24] = 0xF7; // every other flag set, hybrid clear
        assert_eq!(wavpack_hybrid(&h), Some(false));
    }

    #[test]
    fn a_reader_waits_until_the_file_is_open_and_it_is_connected() {
        let opening = Opening::default();
        opening.change(|unready| {
            unready.opening = true;
            unready.connecting.extend([1, 2]);
        });
        let begun = Arc::new(AtomicBool::new(false));
        let (its, tells) = (opening.clone(), begun.clone());
        let reader = std::thread::spawn(move || {
            its.wait(Some(1));
            tells.store(true, Ordering::Relaxed);
        });
        let still_waits = || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            !begun.load(Ordering::Relaxed)
        };
        assert!(still_waits());
        opening.change(|unready| unready.connecting.retain(|bin| *bin != 1));
        assert!(still_waits(), "it is connected, and the file is not open");
        opening.change(|unready| {
            unready.opening = false;
            unready.connecting.push(1);
        });
        assert!(still_waits(), "the file is open, and it is not connected");
        // another one still connecting is not waited for
        opening.change(|unready| unready.connecting.retain(|bin| *bin != 1));
        reader.join().unwrap();
        assert!(begun.load(Ordering::Relaxed));
    }

    #[test]
    fn the_file_is_open_when_set_state_returns_and_not_before() {
        gst::init().unwrap();
        let (opening, pipeline) = (Opening::default(), gst::Pipeline::new());
        let during = Arc::new(Mutex::new(Vec::new()));
        let (its, tells) = (opening.clone(), during.clone());
        pipeline.bus().unwrap().set_sync_handler(move |_, _| {
            tells.lock().unwrap().push(its.unready.0.lock().unwrap().opening);
            gst::BusSyncReply::Drop
        });
        opening.open(pipeline.upcast_ref(), gst::State::Ready).unwrap();
        assert_eq!(*during.lock().unwrap(), [true]);
        assert!(!opening.unready.0.lock().unwrap().opening);
        pipeline.set_state(gst::State::Null).unwrap();
    }

    /// What is wrong with a file that is nothing, found by the thread that looks at what it is, is told only once the
    /// file is open.
    #[test]
    fn a_file_that_is_nothing_is_told_of_after_it_is_open() {
        init().unwrap();
        for bytes in ["", "words, and no sound"] {
            let file =
                std::env::temp_dir().join(format!("onda-nothing-{}-{}", std::process::id(), bytes.len()));
            std::fs::write(&file, bytes).unwrap();
            let uri = glib::filename_to_uri(&file, None).unwrap();
            let playbin = gst::ElementFactory::make("playbin")
                .property("uri", &uri)
                .property(
                    "audio-sink",
                    gst::ElementFactory::make("fakesink").build().unwrap(),
                )
                .property(
                    "video-sink",
                    gst::ElementFactory::make("fakesink").build().unwrap(),
                )
                .build()
                .unwrap();
            let opening = open_only(&playbin, Arc::new(Mutex::new(uri.to_string())));
            let bus = playbin.bus().unwrap();
            // as in a computer that is slow to come back from it
            let _ = playbin.set_state(gst::State::Paused);
            let error = |wait| {
                bus.timed_pop_filtered(gst::ClockTime::from_mseconds(wait), &[gst::MessageType::Error])
            };
            assert!(error(500).is_none(), "{bytes:?}: told before the file is open");
            opening.change(|unready| unready.opening = false);
            assert!(error(2000).is_some(), "{bytes:?}: told once it is open");
            playbin.set_state(gst::State::Null).unwrap();
            std::fs::remove_file(&file).unwrap();
        }
    }
}
