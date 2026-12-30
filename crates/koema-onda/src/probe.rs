//! Reading a file the way the player will: GStreamer opens it, prerolls and says what it is (the
//! tags, the length, the stream) or why it cannot. Nothing is played: the sinks are the ones that
//! drop the data, so no sound device is ever touched.

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use gstreamer as gst;
use gstreamer::prelude::*;

use crate::{cover, cut, lyrics, track::Track};

/// What a file turned out to be.
#[derive(Debug, Default, Clone)]
pub struct Info {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// What the tags say beside those, which only the library keeps.
    pub album_artist: String,
    pub number: Option<u32>,
    pub disc: Option<u32>,
    pub year: Option<i32>,
    pub duration: Option<u64>,
    /// Whether the length is only a guess, some hundredths off.
    pub guessed: bool,
    pub format: String,
    /// What the sound is, as the exclusive mode would read it (none for a video).
    pub sound: Option<onda_exclusivo::FileFormat>,
    /// The picture the file carries, with its extension.
    pub cover: Option<(Vec<u8>, &'static str)>,
    /// Whether the file has a video stream (a cover inside the tags is not one).
    pub video: bool,
}

const WAIT: Duration = Duration::from_secs(8);

/// Opens `path` and reads it. The error is the reason, as GStreamer gives it.
pub fn probe(path: &Path) -> Result<Info, String> {
    read(path, false)
}

/// The same, and a file that does not say how long it is gets a guess: it takes longer.
pub fn probe_and_measure(path: &Path) -> Result<Info, String> {
    read(path, true)
}

fn read(path: &Path, measure: bool) -> Result<Info, String> {
    onda_exclusivo::init().map_err(|error| error.to_string())?;
    let uri = glib::filename_to_uri(path, None).map_err(|error| error.to_string())?;
    let drop = |name: &str| {
        gst::ElementFactory::make("fakesink")
            .name(name)
            .build()
            .map_err(|error| error.to_string())
    };
    let playbin = gst::ElementFactory::make("playbin")
        .property("uri", uri.as_str())
        .property("audio-sink", drop("probe-audio")?)
        .property("video-sink", drop("probe-video")?)
        .build()
        .map_err(|error| error.to_string())?;
    // a picture inside the file is a tag here; a video stream is what makes the file a video
    playbin.set_property_from_str("flags", "audio+video");
    onda_exclusivo::hold_early_sound(&playbin);
    let opening = onda_exclusivo::open_only(&playbin, Arc::new(Mutex::new(uri.to_string())));
    let bus = playbin.bus().ok_or("no bus")?;
    if opening.open(&playbin, gst::State::Paused).is_err() {
        // the reason is on the bus
        let reason = first_error(&bus).unwrap_or_else(|| "the file did not open".to_owned());
        let _ = playbin.set_state(gst::State::Null);
        return Err(reason);
    }
    let mut tags = gst::TagList::new();
    let result = loop {
        let Some(message) = bus.timed_pop_filtered(
            gst::ClockTime::from_nseconds(WAIT.as_nanos() as u64),
            &[
                gst::MessageType::AsyncDone,
                gst::MessageType::Error,
                gst::MessageType::Tag,
            ],
        ) else {
            break Err("reading the file took too long".to_owned());
        };
        match message.view() {
            gst::MessageView::Tag(tag) => {
                tags.make_mut().insert(&tag.tags(), gst::TagMergeMode::Keep);
            }
            gst::MessageView::Error(error) => break Err(error.error().to_string()),
            gst::MessageView::AsyncDone(_) => break Ok(()),
            _ => {}
        }
    };
    let info = result.map(|()| {
        let text = |value: Option<String>| value.unwrap_or_default();
        let mut info = Info {
            title: text(tags.get::<gst::tags::Title>().map(|v| v.get().to_owned())),
            artist: text(
                tags.get::<gst::tags::Artist>()
                    .map(|v| v.get().to_owned())
                    .or_else(|| tags.get::<gst::tags::AlbumArtist>().map(|v| v.get().to_owned())),
            ),
            album: text(tags.get::<gst::tags::Album>().map(|v| v.get().to_owned())),
            album_artist: text(tags.get::<gst::tags::AlbumArtist>().map(|v| v.get().to_owned())),
            number: tags
                .get::<gst::tags::TrackNumber>()
                .map(|v| v.get())
                .filter(|&number| number > 0),
            disc: tags
                .get::<gst::tags::AlbumVolumeNumber>()
                .map(|v| v.get())
                .filter(|&number| number > 0),
            year: tags
                .get::<gst::tags::DateTime>()
                .map(|v| v.get().year())
                .or_else(|| tags.get::<gst::tags::Date>().map(|v| v.get().year().into())),
            duration: length_of(&playbin),
            guessed: false,
            format: describe(&playbin, &tags),
            sound: None,
            cover: None,
            video: playbin.property::<i32>("n-video") > 0,
        };
        if !info.video {
            info.sound = sound_of(&playbin, path);
        }
        info.cover = embedded_cover(&tags);
        if measure && info.duration.is_none() {
            info.duration = guess_length(&playbin);
            info.guessed = true;
        }
        info
    });
    let _ = playbin.set_state(gst::State::Null);
    info
}

fn length_of(playbin: &gst::Element) -> Option<u64> {
    playbin
        .query_duration::<gst::ClockTime>()
        .map(|time| time.nseconds())
}

/// How long a file that does not say it is, as an MP3 may: its parser guesses it as it goes through it, so the file
/// runs for a moment, into the sinks that drop the data.
fn guess_length(playbin: &gst::Element) -> Option<u64> {
    playbin.set_state(gst::State::Playing).ok()?;
    (0..50).find_map(|_| {
        std::thread::sleep(Duration::from_millis(5));
        length_of(playbin)
    })
}

/// What the sound is: a DSD file is read by the exclusive mode's own reader (a decoder would turn it
/// into PCM), anything else is what the decoder hands, read from its caps by the same code the
/// exclusive mode reads a file with.
fn sound_of(playbin: &gst::Element, path: &Path) -> Option<onda_exclusivo::FileFormat> {
    if let Some(dsd) = onda_exclusivo::dsd_file_format(path) {
        return Some(dsd);
    }
    let caps = playbin
        .emit_by_name::<Option<gst::Pad>>("get-audio-pad", &[&0i32])?
        .current_caps()?;
    onda_exclusivo::format_of_caps(&caps)
        .ok()
        .map(|(format, _)| format)
}

fn first_error(bus: &gst::Bus) -> Option<String> {
    let message = bus.timed_pop_filtered(gst::ClockTime::from_mseconds(500), &[gst::MessageType::Error])?;
    match message.view() {
        gst::MessageView::Error(error) => Some(error.error().to_string()),
        _ => None,
    }
}

fn embedded_cover(tags: &gst::TagList) -> Option<(Vec<u8>, &'static str)> {
    let sample = tags
        .get::<gst::tags::Image>()
        .map(|value| value.get())
        .or_else(|| tags.get::<gst::tags::PreviewImage>().map(|value| value.get()))?;
    let buffer = sample.buffer()?;
    let map = buffer.map_readable().ok()?;
    let ext = sample
        .caps()
        .and_then(|caps| caps.structure(0).map(|s| s.name().to_string()))
        .and_then(|name| cover::extension_of(&name))
        .or_else(|| cover::extension_of_bytes(map.as_slice()))?;
    Some((map.as_slice().to_vec(), ext))
}

/// "FLAC · 44.1 kHz": the codec as the tags name it and the rate of the stream; for a video,
/// "H.264 · 1280×720 · AAC · 48.0 kHz".
fn describe(playbin: &gst::Element, tags: &gst::TagList) -> String {
    let has_picture = playbin.property::<i32>("n-video") > 0;
    let sound = describe_sound(playbin, tags, has_picture);
    let size = playbin
        .emit_by_name::<Option<gst::Pad>>("get-video-pad", &[&0i32])
        .and_then(|pad| pad.current_caps())
        .and_then(|caps| gstreamer_video::VideoInfo::from_caps(&caps).ok())
        .map(|info| format!("{}×{}", info.width(), info.height()));
    let Some(size) = size else {
        return sound;
    };
    let codec = tags
        .get::<gst::tags::VideoCodec>()
        .map(|value| value.get().to_owned())
        .unwrap_or_default();
    [codec, size, sound]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn describe_sound(playbin: &gst::Element, tags: &gst::TagList, brief: bool) -> String {
    if brief {
        // under a picture the sound is named by its codec only
        return tags
            .get::<gst::tags::AudioCodec>()
            .map(|value| value.get().to_owned())
            .unwrap_or_default();
    }
    let codec = tags
        .get::<gst::tags::AudioCodec>()
        .map(|value| value.get().to_owned())
        .unwrap_or_default();
    let info = playbin
        .emit_by_name::<Option<gst::Pad>>("get-audio-pad", &[&0i32])
        .and_then(|pad| pad.current_caps())
        .and_then(|caps| gstreamer_audio::AudioInfo::from_caps(&caps).ok());
    let rate = info
        .as_ref()
        .map(|info| format!("{:.1} kHz", info.rate() as f64 / 1000.0));
    // the depth the decoder gives, when it is more than 16 bits it is worth saying
    let depth = info.as_ref().map(|info| info.depth()).filter(|&depth| depth > 16);
    [
        (!codec.is_empty()).then_some(codec),
        depth.map(|depth| format!("{depth} bits")),
        rate,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// Puts in `track` what its file turned out to be. What the file does not say is left as it was.
pub fn settle(track: &mut Track, info: &Info) {
    if track.cue.is_some() {
        // a song of a cue sheet is named by the sheet; the file only fills what the sheet left empty
        if track.artist.is_empty() {
            track.artist.clone_from(&info.artist);
        }
        if track.album.is_empty() {
            track.album.clone_from(&info.album);
        }
    } else {
        // a video is named by its file: the title a stream carries is often only the name of a track
        if !info.title.is_empty() && !info.video {
            track.title.clone_from(&info.title);
        }
        track.artist.clone_from(&info.artist);
        track.album.clone_from(&info.album);
        track.duration = info.duration;
    }
    track.format.clone_from(&info.format);
    track.sound = info.sound;
    track.video = info.video;
    track.problem = None;
    if track.cue.is_some() {
        // its length is its own stretch, as far as the file goes
        match info.duration {
            Some(length) => track.fit(length),
            None => track.duration = track.end_nanos().map(|end| end - track.start_nanos()),
        }
    }
}

/// Reads `path` and fills `track` with what it says: tags, length, format, a copy of the cover (in
/// `cache`), the words beside it, or the reason it does not play. What the file does not say is left as it was.
pub fn fill(track: &mut Track, cache: &Path) {
    track.read = true;
    track.lyrics = lyrics::beside(track);
    track.cut = false;
    match probe(&track.path) {
        Ok(info) => {
            settle(track, &info);
            track.cut = cut::left(&track.path).is_some_and(|left| track.loses_to(left));
            track.cover = match info.cover {
                Some((bytes, ext)) => cover::keep(cache, &bytes, ext).ok(),
                None => None,
            }
            .or_else(|| {
                let folder = track.path.parent().and_then(cover::in_folder)?;
                cover::keep_file(cache, &folder).ok()
            });
        }
        Err(reason) => {
            track.sound = None;
            track.problem = Some(reason);
        }
    }
}
