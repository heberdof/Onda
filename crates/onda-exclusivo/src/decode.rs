//! Decoding with GStreamer: only decoding. No converter, no resampler and no volume is ever
//! put in the chain; planar sound is interleaved here, which changes no value.

use crate::format::{FileFormat, Sample};
use crate::seek::{Landing, Seeking, frame_of, time_of};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_audio as gst_audio;
use std::path::Path;
use std::sync::{Arc, Mutex};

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
    pipeline: gst::Pipeline,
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
        gst::init().map_err(|e| e.to_string())?;
        let pipeline = gst::Pipeline::new();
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

        pipeline
            .set_state(gst::State::Paused)
            .map_err(|_| bus_error(&pipeline, "cannot start"))?;
        // A file that is not sound raises an error on the bus and never prerolls: look at both.
        let started = std::time::Instant::now();
        let preroll = loop {
            if let Some(s) = sink.try_pull_preroll(gst::ClockTime::from_mseconds(50)) {
                break s;
            }
            let failed = bus_error(&pipeline, "");
            if !failed.is_empty() || sink.is_eos() || started.elapsed() > std::time::Duration::from_secs(30) {
                let _ = pipeline.set_state(gst::State::Null);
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
            let _ = pipeline.set_state(gst::State::Null);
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
    /// sound: the next chunk is `None`.
    pub fn seek(&mut self, frame: u64) -> Result<(), String> {
        let rate = self.format.rate as u64;
        self.finished = false;
        let total = self
            .pipeline
            .query_duration::<gst::ClockTime>()
            .map(|d| frame_of(d, rate));
        if total.is_some_and(|t| frame >= t) {
            self.finished = true;
            return Ok(());
        }
        self.seeking = Seeking::to(frame);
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

    /// The next decoded frames, interleaved, in the file format; `None` at the end of the file.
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
                Landing::Before => {}
                Landing::Rewind => self.rewind()?,
            }
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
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
    use super::wavpack_hybrid;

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
}
