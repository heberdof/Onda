//! DSD files: `.dsf` is read through GStreamer's demuxer, `.dff` (DSDIFF) by the reader below.
//! Both give the rest of the crate the same thing: the DSD rate, the channels, and the bits as
//! bytes with one channel after the other byte by byte (a frame is one byte of every channel),
//! the first bit played in bit 7. Nothing here filters, converts or scales the sound.

use crate::format::{FileFormat, Sample};
use crate::seek::{Landing, Seeking, frame_of, time_of};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The kind of DSD file a file starts like, looking at its first bytes (not its name).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DsdKind {
    Dsf,
    Dff,
}

pub fn kind_of_header(head: &[u8]) -> Option<DsdKind> {
    if head.starts_with(b"DSD ") {
        Some(DsdKind::Dsf)
    } else if head.len() >= 16 && head.starts_with(b"FRM8") && &head[12..16] == b"DSD " {
        Some(DsdKind::Dff)
    } else {
        None
    }
}

pub fn kind_of(path: &Path) -> Option<DsdKind> {
    let mut head = [0u8; 16];
    let n = File::open(path).ok()?.read(&mut head).ok()?;
    kind_of_header(&head[..n])
}

/// What a DSD file has, read the way the player reads it; `None` for a file that is not DSD (or
/// that cannot be read as one).
pub fn dsd_file_format(path: &Path) -> Option<FileFormat> {
    kind_of(path)?;
    DsdSource::open(path).ok().map(|source| source.format())
}

/// A DSD file being read.
pub struct DsdSource {
    format: FileFormat,
    reader: Reader,
}

enum Reader {
    Dsf(Dsf),
    Dff(Dff),
}

impl DsdSource {
    pub fn open(path: &Path) -> Result<DsdSource, String> {
        match kind_of(path) {
            Some(DsdKind::Dff) => {
                let (format, dff) = Dff::open(path)?;
                Ok(DsdSource {
                    format,
                    reader: Reader::Dff(dff),
                })
            }
            Some(DsdKind::Dsf) => {
                let (format, dsf) = Dsf::open(path)?;
                Ok(DsdSource {
                    format,
                    reader: Reader::Dsf(dsf),
                })
            }
            None => Err("not a DSD file".into()),
        }
    }

    /// `rate` is the DSD rate: bits per second of each channel (2822400 for DSD64).
    pub fn format(&self) -> FileFormat {
        self.format
    }

    /// The next bytes, a whole number of frames; `None` at the end of the sound.
    pub fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        match &mut self.reader {
            Reader::Dsf(d) => d.next_chunk(),
            Reader::Dff(d) => d.next_chunk(),
        }
    }

    /// Whether the file can be moved at all (a pipe cannot): it only asks.
    pub fn seekable(&self) -> bool {
        match &self.reader {
            Reader::Dsf(d) => crate::seek::seekable(&d.pipeline),
            Reader::Dff(_) => true,
        }
    }

    /// Moves to a frame of the file (one byte of every channel, eight bits of each): the next
    /// chunk starts exactly there. A frame past the end ends the sound.
    pub fn seek(&mut self, frame: u64) -> Result<(), String> {
        match &mut self.reader {
            Reader::Dsf(d) => d.seek(frame),
            Reader::Dff(d) => d.seek(frame),
        }
    }
}

/// The most channels a DSD file may have here: DSDIFF names up to 6 (5.1) and the sound devices
/// take at most 8. Above it the header is taken for a lie, and nothing is allocated for it.
const MAX_CHANNELS: u32 = 8;

fn dsd_format(rate: u32, channels: u32) -> Result<FileFormat, String> {
    if channels > MAX_CHANNELS {
        return Err(format!(
            "a DSD file of {channels} channels: at most {MAX_CHANNELS} are played"
        ));
    }
    if channels == 0 || rate == 0 || rate % 8 != 0 {
        return Err(format!(
            "a DSD file of {channels} channels at {rate} Hz is not valid"
        ));
    }
    Ok(FileFormat {
        sample: Sample::Dsd1,
        rate,
        channels,
    })
}

// ---- .dsf, through GStreamer's demuxer ----

struct Dsf {
    pipeline: gst::Pipeline,
    sink: gst_app::AppSink,
    channels: usize,
    rate: u64,
    lsb_first: bool,
    interleaved: bool,
    seeking: Seeking,
    finished: bool,
}

impl Dsf {
    fn open(path: &Path) -> Result<(FileFormat, Dsf), String> {
        crate::init().map_err(|e| e.to_string())?;
        let pipeline = gst::Pipeline::new();
        let make = |name: &str| {
            gst::ElementFactory::make(name)
                .build()
                .map_err(|e| format!("no {name} in GStreamer: {e}"))
        };
        let src = make("filesrc")?;
        src.set_property("location", path.to_string_lossy().as_ref());
        // The demuxer hands the bits as they are in the file: no decoder, no converter.
        let demux = make("avdemux_dsf")?;
        let sink = gst_app::AppSink::builder()
            .caps(&gst::Caps::builder("audio/x-dsd").build())
            .sync(false)
            .max_buffers(4)
            .build();
        pipeline
            .add_many([&src, &demux, sink.upcast_ref()])
            .map_err(|e| e.to_string())?;
        src.link(&demux).map_err(|e| e.to_string())?;
        let sink_pad = sink.static_pad("sink").unwrap();
        demux.connect_pad_added(move |_, pad| {
            if !sink_pad.is_linked() {
                let _ = pad.link(&sink_pad);
            }
        });
        pipeline
            .set_state(gst::State::Paused)
            .map_err(|_| "cannot start reading the DSD file".to_string())?;
        let started = std::time::Instant::now();
        let preroll = loop {
            if let Some(s) = sink.try_pull_preroll(gst::ClockTime::from_mseconds(50)) {
                break s;
            }
            let failed = bus_error(&pipeline);
            if failed.is_some() || sink.is_eos() || started.elapsed().as_secs() > 30 {
                let _ = pipeline.set_state(gst::State::Null);
                return Err(failed.unwrap_or_else(|| "no sound in the DSD file".into()));
            }
        };
        let s = preroll
            .caps()
            .and_then(|c| c.structure(0))
            .ok_or("a DSD sample without a format")?;
        let get = |f: &str| s.get::<i32>(f).map_err(|e| format!("DSD caps: {f}: {e}"));
        let format_name = s.get::<&str>("format").map_err(|e| e.to_string())?;
        if format_name != "DSDU8" {
            return Err(format!(
                "the DSD reader hands {format_name}, not bytes: not played"
            ));
        }
        let channels = get("channels")? as u32;
        // For one-byte words the caps rate is bytes per second of each channel.
        let rate = (get("rate")? as u32)
            .checked_mul(8)
            .ok_or("the DSD rate is too large")?;
        let lsb_first = s.get::<bool>("reversed-bytes").unwrap_or(false);
        let interleaved = s.get::<&str>("layout").map_err(|e| e.to_string())? == "interleaved";
        let format = dsd_format(rate, channels)?;
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|_| "cannot play the DSD file".to_string())?;
        Ok((
            format,
            Dsf {
                pipeline,
                sink,
                channels: channels as usize,
                rate: rate as u64,
                lsb_first,
                interleaved,
                seeking: Seeking::default(),
                finished: false,
            },
        ))
    }

    fn seek(&mut self, frame: u64) -> Result<(), String> {
        self.finished = false;
        let rate = self.rate / 8;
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
            if total.is_none() {
                self.finished = true;
                self.seeking = Seeking::default();
                return Ok(());
            }
            return Err("the DSD file cannot be sought".into());
        }
        Ok(())
    }

    fn rewind(&mut self) -> Result<(), String> {
        self.pipeline
            .seek_simple(
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::ClockTime::ZERO,
            )
            .map_err(|_| "the DSD file cannot be sought".to_string())?;
        self.seeking.from_start();
        Ok(())
    }

    fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        if self.finished {
            return Ok(None);
        }
        loop {
            if let Some(chunk) = self.read()? {
                return Ok(chunk);
            }
        }
    }

    /// One buffer: `Some(chunk)` to hand on, `None` to read on (it came before the frame asked).
    fn read(&mut self) -> Result<Option<Option<Vec<u8>>>, String> {
        let sample = match self.sink.pull_sample() {
            Ok(s) => s,
            Err(_) if self.sink.is_eos() => return Ok(Some(None)),
            Err(_) => {
                return Err(bus_error(&self.pipeline).unwrap_or_else(|| "reading stopped".into()));
            }
        };
        let buffer = sample.buffer().ok_or("a DSD sample without data")?;
        let rate = self.rate / 8;
        let at = buffer.pts().map(|t| frame_of(t, rate));
        let map = buffer.map_readable().map_err(|e| e.to_string())?;
        let bytes = map.as_slice();
        let ch = self.channels;
        if bytes.len() % ch != 0 {
            return Err("a DSD buffer is not a whole number of frames".into());
        }
        let mut out = if self.interleaved {
            bytes.to_vec()
        } else {
            // One plane after the other, each with the same number of bytes.
            let n = bytes.len() / ch;
            let mut out = Vec::with_capacity(bytes.len());
            for i in 0..n {
                for c in 0..ch {
                    out.push(bytes[c * n + i]);
                }
            }
            out
        };
        if self.lsb_first {
            // Only the order of the bits inside each byte turns; no bit changes its value.
            out.iter_mut().for_each(|b| *b = b.reverse_bits());
        }
        drop(map);
        match self.seeking.filter(at, out, ch)? {
            Landing::Chunk(out) => Ok(Some(Some(out))),
            Landing::Before => Ok(None),
            Landing::Rewind => {
                self.rewind()?;
                Ok(None)
            }
        }
    }
}

impl Drop for Dsf {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn bus_error(pipeline: &gst::Pipeline) -> Option<String> {
    let bus = pipeline.bus()?;
    while let Some(msg) = bus.pop_filtered(&[gst::MessageType::Error]) {
        if let gst::MessageView::Error(e) = msg.view() {
            return Some(e.error().to_string());
        }
    }
    None
}

// ---- .dff (DSDIFF), our own reader ----
//
// The file is a `FRM8` chunk holding `DSD `, then local chunks: `FVER`, `PROP` (a `SND ` property
// chunk with `FS  ` the rate, `CHNL` the channels, `CMPR` the compression) and `DSD ` the sound.
// Every chunk has a 4-byte name and a 64-bit big endian size, and is padded to an even size.
// The sound is the bytes of the channels one by one, the first bit played in bit 7.

struct Dff {
    file: File,
    /// Where the sound starts in the file, and how many bytes it has (whole frames).
    start: u64,
    size: u64,
    left: u64,
    frame: usize,
    /// The file ended before the sound its chunk declares: what was there is played, then it fails.
    cut: bool,
}

const CHUNK_FRAMES: usize = 16384;
/// A real `PROP` chunk has a few dozen bytes; one above this is refused, never read.
const MAX_PROP: u64 = 64 * 1024;

fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes(b[..8].try_into().unwrap())
}

impl Dff {
    fn open(path: &Path) -> Result<(FileFormat, Dff), String> {
        let mut file = File::open(path).map_err(|e| e.to_string())?;
        let total = file.metadata().map_err(|e| e.to_string())?.len();
        let mut head = [0u8; 16];
        file.read_exact(&mut head)
            .map_err(|_| "the DSDIFF file is cut short")?;
        let end = be64(&head[4..12]).saturating_add(12).min(total);
        let mut rate = None;
        let mut channels = None;
        let mut position = 16u64;
        while end.saturating_sub(position) >= 12 {
            let mut h = [0u8; 12];
            file.seek(SeekFrom::Start(position)).map_err(|e| e.to_string())?;
            file.read_exact(&mut h)
                .map_err(|_| "the DSDIFF file is cut short")?;
            let size = be64(&h[4..]);
            let body = position + 12;
            match &h[..4] {
                b"PROP" => {
                    let size = size.min(end.saturating_sub(body));
                    if size > MAX_PROP {
                        return Err(format!("the DSDIFF property chunk is too large ({size} bytes)"));
                    }
                    let mut prop = vec![0u8; size as usize];
                    file.read_exact(&mut prop)
                        .map_err(|_| "the DSDIFF file is cut short")?;
                    if prop.starts_with(b"SND ") {
                        read_prop(&prop[4..], &mut rate, &mut channels)?;
                    }
                }
                b"DSD " => {
                    let (rate, channels) = match (rate, channels) {
                        (Some(r), Some(c)) => (r, c),
                        _ => return Err("the DSDIFF file has no rate or channels before its sound".into()),
                    };
                    let format = dsd_format(rate, channels)?;
                    let frame = channels as usize;
                    // A last half frame is not sound of every channel: it is never played.
                    let left = size - size % frame as u64;
                    let cut = false;
                    return Ok((
                        format,
                        Dff {
                            start: body,
                            size: left,
                            file,
                            left,
                            frame,
                            cut,
                        },
                    ));
                }
                _ => {}
            }
            position = body
                .checked_add(size)
                .and_then(|p| p.checked_add(size & 1))
                .ok_or("a DSDIFF chunk is too large")?;
        }
        Err("no sound in the DSDIFF file".into())
    }

    fn seek(&mut self, frame: u64) -> Result<(), String> {
        let at = frame.saturating_mul(self.frame as u64).min(self.size);
        self.file
            .seek(SeekFrom::Start(self.start + at))
            .map_err(|e| e.to_string())?;
        self.left = self.size - at;
        self.cut = false;
        Ok(())
    }

    fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        if self.cut {
            return Err("the DSDIFF file ends before its sound does".into());
        }
        if self.left == 0 {
            return Ok(None);
        }
        let n = self.left.min((CHUNK_FRAMES * self.frame) as u64) as usize;
        let mut buf = vec![0u8; n];
        let mut got = 0;
        while got < n {
            match self.file.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(k) => got += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        self.left -= got as u64;
        if got < n {
            self.cut = true;
            buf.truncate(got - got % self.frame);
        }
        Ok(Some(buf))
    }
}

fn read_prop(mut p: &[u8], rate: &mut Option<u32>, channels: &mut Option<u32>) -> Result<(), String> {
    while p.len() >= 12 {
        let size = usize::try_from(be64(&p[4..12])).unwrap_or(usize::MAX);
        let body = p
            .get(12..12usize.saturating_add(size))
            .ok_or("a DSDIFF property is cut short")?;
        match &p[..4] {
            b"FS  " if body.len() >= 4 => {
                *rate = Some(u32::from_be_bytes(body[..4].try_into().unwrap()));
            }
            b"CHNL" if body.len() >= 2 => {
                *channels = Some(u16::from_be_bytes([body[0], body[1]]) as u32);
            }
            b"CMPR" if body.len() >= 4 && &body[..4] != b"DSD " => {
                return Err(format!(
                    "this DSDIFF file is compressed ({}): only uncompressed DSD is played",
                    String::from_utf8_lossy(&body[..4]).trim()
                ));
            }
            _ => {}
        }
        p = p
            .get(12usize.saturating_add(size).saturating_add(size & 1)..)
            .unwrap_or(&[]);
    }
    Ok(())
}

// ---- the bits to the device ----

use crate::format::{Agreement, DOP_MARKERS, DSD_SILENCE, DsdMode};

/// Regroups the bytes of a DSD track into frames of the device, natively or as DoP, keeping what
/// does not yet fill a frame for the next bytes: so that across buffers, and across the joint of
/// two tracks on the same open device, no bit is lost, inserted or repeated and the DoP markers go
/// on alternating without a break.
pub struct Packer {
    mode: DsdMode,
    sample: Sample,
    channels: usize,
    pending: Vec<u8>,
    marker: usize,
}

impl Packer {
    pub fn new(agreement: &Agreement) -> Option<Packer> {
        Some(Packer {
            mode: agreement.dsd?,
            sample: agreement.device.sample,
            channels: agreement.device.channels as usize,
            pending: Vec::new(),
            marker: 0,
        })
    }

    /// Bytes of each channel one device frame holds.
    fn group(&self) -> usize {
        match self.mode {
            DsdMode::Native(l) => l.bytes(),
            DsdMode::Dop => 2,
        }
    }

    /// Takes whole frames of the file (one byte of every channel each) and appends the frames
    /// of the device they make.
    /// Bytes of each channel one device frame holds (the unit of a seek in the file is the byte).
    pub(crate) fn bytes_per_frame(&self) -> u64 {
        self.group() as u64
    }

    /// `frames` frames made by [`Packer::push`] were not written (a seek came): the markers go back
    /// by as many, so that the next frame written carries the one the device expects.
    pub(crate) fn unwrite(&mut self, frames: usize) {
        if matches!(self.mode, DsdMode::Dop) {
            self.marker ^= frames & 1;
        }
    }

    /// A seek: the bits that waited for a whole frame belong to the place left, so they are
    /// forgotten. The alternation of the DoP markers goes on from where it was.
    pub(crate) fn forget_pending(&mut self) {
        self.pending.clear();
    }

    pub fn push(&mut self, bytes: &[u8], out: &mut Vec<u8>) {
        self.pending.extend_from_slice(bytes);
        let (ch, g) = (self.channels, self.group());
        let size = g * ch;
        let whole = self.pending.len() / size * size;
        for group in self.pending[..whole].chunks_exact(size) {
            match self.mode {
                DsdMode::Native(layout) => {
                    for c in 0..ch {
                        for j in 0..g {
                            let at = if layout.little_endian() { g - 1 - j } else { j };
                            out.push(group[at * ch + c]);
                        }
                    }
                }
                DsdMode::Dop => {
                    let marker = DOP_MARKERS[self.marker] as u32;
                    self.marker ^= 1;
                    for c in 0..ch {
                        let v = marker << 16 | (group[c] as u32) << 8 | group[ch + c] as u32;
                        match self.sample {
                            Sample::S24 => out.extend_from_slice(&v.to_le_bytes()[..3]),
                            Sample::S32 => out.extend_from_slice(&(v << 8).to_le_bytes()),
                            _ => out.extend_from_slice(&v.to_le_bytes()),
                        }
                    }
                }
            }
        }
        self.pending.drain(..whole);
    }

    /// The end of the sound on this open device: what is left is filled up with DSD silence to
    /// make the last frame (the only bits ever added).
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        let size = self.group() * self.channels;
        let rest = self.pending.len() % size;
        if rest > 0 {
            self.push(&vec![DSD_SILENCE; size - rest], out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_of_a_file_says_what_it_is() {
        assert_eq!(
            kind_of_header(b"DSD \x1c\0\0\0\0\0\0\0\0\0\0\0"),
            Some(DsdKind::Dsf)
        );
        assert_eq!(kind_of_header(b"FRM8\0\0\0\0\0\0\0\0DSD "), Some(DsdKind::Dff));
        assert_eq!(kind_of_header(b"RIFF\0\0\0\0WAVEfmt "), None);
        assert_eq!(kind_of_header(b"FRM8\0\0\0\0\0\0\0\0AIFF"), None);
    }
}
