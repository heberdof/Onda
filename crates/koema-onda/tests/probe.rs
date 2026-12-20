//! Reading files: tags, length, covers, and the reason a file does not play.

mod common;

use common::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use koema_onda::{probe, track::Track};

/// A PNG of one pixel.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00,
    0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00,
    0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05,
    0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42,
    0x60, 0x82,
];

fn flac_with_cover(path: &std::path::Path) {
    let pipeline = gst::parse::launch(&format!(
        "audiotestsrc num-buffers=20 samplesperbuffer=1024 ! audioconvert ! flacenc name=enc ! filesink location=\"{}\"",
        path.display()
    ))
    .unwrap();
    let encoder = pipeline
        .downcast_ref::<gst::Bin>()
        .unwrap()
        .by_name("enc")
        .unwrap();
    let setter = encoder.dynamic_cast_ref::<gst::TagSetter>().unwrap();
    let sample = gst::Sample::builder()
        .buffer(&gst::Buffer::from_slice(PNG.to_vec()))
        .caps(&gst::Caps::builder("image/png").build())
        .build();
    setter.add_tag::<gst::tags::Image>(&sample, gst::TagMergeMode::Replace);
    setter.add_tag::<gst::tags::Title>(&"Farol de Papel", gst::TagMergeMode::Replace);
    setter.add_tag::<gst::tags::Artist>(&"Marina Calado", gst::TagMergeMode::Replace);
    setter.add_tag::<gst::tags::Album>(&"Maré Mansa", gst::TagMergeMode::Replace);
    pipeline.set_state(gst::State::Playing).unwrap();
    pipeline
        .bus()
        .unwrap()
        .timed_pop_filtered(
            gst::ClockTime::from_seconds(20),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        )
        .unwrap();
    pipeline.set_state(gst::State::Null).unwrap();
}

#[test]
fn the_tags_the_length_and_the_cover_a_file_carries_are_read_and_the_cover_is_copied_to_the_cache() {
    setup();
    let dir = temp();
    let file = path_in(&dir, "farol.flac");
    flac_with_cover(&file);
    let mut track = Track::from_path(&file);
    let cache = path_in(&dir, "cache");
    probe::fill(&mut track, &cache);
    assert_eq!(track.problem, None);
    assert_eq!(
        (track.title.as_str(), track.artist.as_str(), track.album.as_str()),
        ("Farol de Papel", "Marina Calado", "Maré Mansa")
    );
    let duration = track.duration.expect("the length");
    assert!(duration.abs_diff(464_399_092) < 20_000_000, "{duration}");
    let cover = track.cover.expect("the cover the file carries");
    assert!(
        cover.starts_with(&cache),
        "a copy in Onda's own cache, not the person's folder"
    );
    assert_eq!(std::fs::read(cover).unwrap(), PNG);
    assert!(track.format.contains("FLAC"), "format: {}", track.format);
}

#[test]
fn a_cover_that_lies_in_the_folder_is_used_when_the_file_has_none() {
    setup();
    let dir = temp();
    let file = path_in(&dir, "tom.wav");
    make_tone(&file, FORMATS[1], 0.3, 440, "");
    std::fs::write(path_in(&dir, "cover.png"), PNG).unwrap();
    let mut track = Track::from_path(&file);
    let cache = path_in(&dir, "cache");
    probe::fill(&mut track, &cache);
    assert_eq!(std::fs::read(track.cover.unwrap()).unwrap(), PNG);
    assert!(
        path_in(&dir, "cover.png").is_file(),
        "the person's file is as it was"
    );
}

#[test]
fn what_is_not_sound_says_why() {
    setup();
    let dir = temp();
    let file = path_in(&dir, "words.mp3");
    std::fs::write(&file, b"only words in here, no sound").unwrap();
    let mut track = Track::from_path(&file);
    probe::fill(&mut track, &path_in(&dir, "cache"));
    let why = track.problem.expect("it does not play");
    assert!(!why.is_empty());
    let missing = probe::probe(&path_in(&dir, "none.flac"));
    assert!(missing.is_err());
}
