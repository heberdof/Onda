//! Why a file does not play, in words a person understands. GStreamer's own sentence ("Could not
//! determine type of stream") stays on the track as the technical detail; what the window says is
//! one of a few kinds, told apart by what went wrong, not by the words of the sentence (which GStreamer
//! translates into the language of the session).

use std::{
    io::{ErrorKind, Read},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use gstreamer as gst;
use gstreamer::prelude::*;

use crate::{
    elsewhere,
    i18n::{fill, gettext},
    track::Track,
};

/// What went wrong with a file that does not play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// It is not a sound or video file at all (a text, a picture, a cut-off name).
    NotMedia,
    /// A sound or video file whose format this computer has no decoder for; the name of the format
    /// when GStreamer says it.
    Unsupported(Option<String>),
    /// What it names is on the internet, and Onda plays what is here.
    Elsewhere,
    /// The file is not there now: it is gone, or its disk is not plugged in.
    Missing,
    /// The file cannot be read: the person may not open it, or its disk fails.
    Unreadable,
    /// The file opens but its content is wrong or cut short.
    Damaged,
    /// A song of a cue sheet that starts where the sound file has already ended.
    PastEnd,
    /// Nothing more is known.
    Other,
}

impl Failure {
    /// What went wrong, as a short phrase, with no capital and no full stop: for a line of the Fila.
    pub fn short(&self) -> String {
        match self {
            Failure::NotMedia => gettext("não é um arquivo de som nem de vídeo"),
            Failure::Unsupported(Some(format)) => {
                fill(gettext("este computador não sabe tocar o formato {}"), &[format])
            }
            Failure::Unsupported(None) => gettext("este computador não sabe tocar o formato deste arquivo"),
            Failure::Elsewhere => gettext(
                "este arquivo aponta para um endereço da internet, e o Onda só toca o que está neste computador",
            ),
            Failure::Missing | Failure::Unreadable => gettext("não foi possível ler o arquivo"),
            Failure::Damaged => gettext("o arquivo está danificado ou incompleto"),
            Failure::PastEnd => gettext("a folha põe esta música depois do fim do arquivo de som"),
            Failure::Other => gettext("não foi possível abrir o arquivo"),
        }
    }

    /// The same as a sentence.
    pub fn sentence(&self) -> String {
        let short = self.short();
        let mut letters = short.chars();
        match letters.next() {
            Some(first) => format!("{}{}.", first.to_uppercase(), letters.as_str()),
            None => String::new(),
        }
    }
}

/// How long GStreamer is given to say what is wrong.
const WAIT: Duration = Duration::from_secs(8);

/// Whether the file can be opened and read from its start (a folder cannot).
fn readable(path: &Path) -> bool {
    std::fs::File::open(path)
        .and_then(|mut file| file.read(&mut [0u8; 1]))
        .is_ok()
}

/// What went wrong with a file the reader could not open: asks GStreamer again, this time keeping the
/// kind of its answer.
pub fn diagnose(path: &Path) -> Failure {
    if !readable(path) {
        return not_read(path);
    }
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() == 0) {
        return Failure::Damaged;
    }
    ask(path)
}

/// What went wrong with a file that opened and then failed while it played. Only what is known is said:
/// the file is gone or unreadable now, or GStreamer finds the same fault when it reads it again; a file
/// that reads well and still failed (the sink could not open, a fault in the middle) is `Other`,
/// because the player gives only a sentence, not the kind.
pub fn at_playback(path: &Path) -> Failure {
    if readable(path) { ask(path) } else { not_read(path) }
}

fn not_read(path: &Path) -> Failure {
    absent(path).map_or(Failure::Unreadable, |_| Failure::Missing)
}

/// What the system says of a file that is not there; none of one that is, or of which that is not known.
pub(crate) fn absent(path: &Path) -> Option<String> {
    let error = path.metadata().err()?;
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory).then(|| error.to_string())
}

/// The kind of failure of a track that does not play (`None` for one that does): what the track
/// carries, else "could not open". It touches nothing outside memory: the window asks it for every row,
/// and a file on a share that stopped answering must not hang the window. Finding out more is
/// `diagnose` and `at_playback`, off the main loop.
pub fn of(track: &Track) -> Option<Failure> {
    track.problem.as_ref()?;
    Some(track.failure.clone().unwrap_or(Failure::Other))
}

/// GStreamer's answer, or, for a file it refuses because all it has is an address of the internet, that.
fn ask(path: &Path) -> Failure {
    let mut only_points = false;
    let found = ask_gstreamer(path, &mut only_points).unwrap_or(Failure::Other);
    if elsewhere::points_to_the_internet(path, only_points) {
        Failure::Elsewhere
    } else {
        found
    }
}

/// The kinds of stream that are nothing but the addresses of others.
const LISTS: [&str; 4] = [
    "text/uri-list",
    "application/x-hls",
    "application/dash+xml",
    "application/vnd.ms-sstr+xml",
];

/// `only_points` becomes true when what does not play is a file that only says where another is.
fn ask_gstreamer(path: &Path, only_points: &mut bool) -> Option<Failure> {
    onda_exclusivo::init().ok()?;
    let uri = glib::filename_to_uri(path, None).ok()?;
    let drop = |name: &str| gst::ElementFactory::make("fakesink").name(name).build().ok();
    let playbin = gst::ElementFactory::make("playbin")
        .property("uri", uri.as_str())
        .property("audio-sink", drop("diagnose-audio")?)
        .property("video-sink", drop("diagnose-video")?)
        .build()
        .ok()?;
    playbin.set_property_from_str("flags", "audio+video");
    onda_exclusivo::hold_early_sound(&playbin);
    let opening = onda_exclusivo::open_only(&playbin, Arc::new(Mutex::new(uri.to_string())));
    let bus = playbin.bus()?;
    let _ = opening.open(&playbin, gst::State::Paused);
    let mut missing: Option<String> = None;
    let found = loop {
        let Some(message) = bus.timed_pop_filtered(
            gst::ClockTime::from_nseconds(WAIT.as_nanos() as u64),
            &[
                gst::MessageType::Error,
                gst::MessageType::Element,
                gst::MessageType::AsyncDone,
            ],
        ) else {
            break None;
        };
        match message.view() {
            gst::MessageView::Element(element) => {
                // a decoder is missing: the structure says for which format
                if let Some(structure) = element.structure().filter(|s| s.name() == "missing-plugin") {
                    // the kind of a stream; or the address of another file, which has no source here
                    let source = structure.get::<&str>("type") == Ok("urisource");
                    let stream = structure.get::<gst::Caps>("detail").ok();
                    let stream = stream.as_deref().and_then(|caps| caps.structure(0));
                    *only_points |=
                        source || stream.is_some_and(|stream| LISTS.contains(&stream.name().as_str()));
                    missing = Some(stream.map(format_of_stream).unwrap_or_default());
                }
            }
            gst::MessageView::Error(error) => {
                // the bin that sorts the stream says "wrong type" of a file it cannot sort (a text); a
                // parser or decoder says it of a stream that began well and does not go on
                let sorting = error
                    .src()
                    .and_then(|source| source.downcast_ref::<gst::Element>())
                    .and_then(|element| element.factory())
                    .is_some_and(|factory| {
                        let name = factory.name();
                        name.contains("decodebin") || name.contains("typefind")
                    });
                // it has no sound of its own, only where another file is
                if opening.refused() {
                    *only_points = true;
                    break Some(Failure::Unsupported(None));
                }
                break Some(classify(&error.error(), missing.take(), sorting));
            }
            // it does open: whatever failed before did not stop it
            _ => break None,
        }
    };
    let _ = playbin.set_state(gst::State::Null);
    found
}

/// How a person knows the format of a stream, from the kind a missing-plugin message says it needs
/// ("audio/x-flac" is FLAC). GStreamer's own description of the decoder is not used: it comes in the
/// language of the session, with the word for "decoder" in it.
fn format_of_stream(stream: &gst::StructureRef) -> String {
    let kind = stream.name().as_str();
    let subtype = kind.split_once('/').map_or(kind, |(_, subtype)| subtype);
    let version = stream.get::<i32>("mpegversion").unwrap_or(0);
    match (kind, version) {
        ("audio/mpeg", 1) => "MP3".to_owned(),
        ("audio/mpeg", 2 | 4) => "AAC".to_owned(),
        ("video/mpeg", _) => "MPEG".to_owned(),
        ("video/x-h264", _) => "H.264".to_owned(),
        ("video/x-h265", _) => "H.265".to_owned(),
        _ => {
            let subtype = subtype.trim_start_matches("x-");
            // short names are acronyms (FLAC, WMA, ALAC); longer ones are words
            if subtype.chars().count() <= 4 {
                subtype.to_uppercase()
            } else {
                let mut letters = subtype.chars();
                letters
                    .next()
                    .map(|first| first.to_uppercase().chain(letters).collect())
                    .unwrap_or_default()
            }
        }
    }
}

fn classify(error: &glib::Error, missing: Option<String>, sorting: bool) -> Failure {
    if error.matches(gst::StreamError::TypeNotFound)
        || (sorting && error.matches(gst::StreamError::WrongType))
    {
        Failure::NotMedia
    } else if missing.is_some()
        || error.matches(gst::StreamError::CodecNotFound)
        || error.matches(gst::CoreError::MissingPlugin)
    {
        Failure::Unsupported(missing.filter(|name| !name.is_empty()))
    } else if error.is::<gst::ResourceError>() {
        Failure::Unreadable
    } else if error.is::<gst::StreamError>() {
        Failure::Damaged
    } else {
        Failure::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(kind: &str, version: Option<i32>) -> String {
        gst::init().unwrap();
        let mut stream = gst::Structure::builder(kind);
        if let Some(version) = version {
            stream = stream.field("mpegversion", version);
        }
        format_of_stream(&stream.build())
    }

    #[test]
    fn a_format_is_named_the_way_a_person_knows_it() {
        assert_eq!(named("audio/x-flac", None), "FLAC");
        assert_eq!(named("audio/mpeg", Some(1)), "MP3");
        assert_eq!(named("audio/mpeg", Some(4)), "AAC");
        assert_eq!(named("video/x-h264", None), "H.264");
        assert_eq!(named("audio/x-wma", None), "WMA");
        assert_eq!(named("audio/x-vorbis", None), "Vorbis");
    }
}
