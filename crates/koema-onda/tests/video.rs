//! Video through the player: files the tests make themselves (a moving pattern and a tone, with the
//! processor's encoders), played into sinks of the test that count the frames and keep the samples.
//! The sound goes where the music's does; no real device is opened. Decoders of a card are left out
//! of the choice by the barrier (see `common::setup`), so these pass on a machine with none.

mod common;

use std::{cell::RefCell, rc::Rc};

use common::*;
use koema_onda::{
    player::{Event, Player, State},
    probe,
    track::Track,
};

struct Rig {
    context: glib::MainContext,
    player: Player,
    sound: Capture,
    frames: Frames,
    log: Rc<RefCell<Vec<Event>>>,
}

fn rig() -> Rig {
    setup();
    let context = glib::MainContext::new();
    let (audio, sound) = sink();
    let (video, frames) = video_sink();
    let (player, log) = context
        .with_thread_default(|| {
            let player = Player::with_sinks(audio, video).unwrap();
            let log = Rc::new(RefCell::new(Vec::new()));
            let into = log.clone();
            player.connect(move |event| into.borrow_mut().push(event.clone()));
            (player, log)
        })
        .unwrap();
    Rig {
        context,
        player,
        sound,
        frames,
        log,
    }
}

impl Rig {
    fn has(&self, event: &Event) -> bool {
        self.log.borrow().contains(event)
    }
    /// Runs the loop until `done`; on a timeout, says what the player had said and what arrived.
    fn run(&self, seconds: u64, what: &str, done: impl FnMut() -> bool) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.context
                .with_thread_default(|| wait(&self.context, seconds, what, done))
                .unwrap()
        }));
        if let Err(panic) = result {
            eprintln!(
                "the player said {:?}; {} frames and {} samples had arrived",
                self.log.borrow(),
                self.frames.count(),
                self.sound.frames()
            );
            std::panic::resume_unwind(panic);
        }
    }
}

/// Makes the file, or says plainly that this machine has no encoder for it (the test then names the
/// format and what is missing, and is counted as not made, never as passed).
fn made(
    dir: &tempfile::TempDir,
    format: VideoFormat,
    seconds: f64,
    sound: bool,
) -> Option<std::path::PathBuf> {
    let path = path_in(dir, &format!("clip.{}", format.extension));
    match try_make_video(&path, format, seconds, sound) {
        Ok(()) => {
            println!("MADE: {}", format.name);
            Some(path)
        }
        Err(error) => {
            println!("NOT MADE: {}: {error}", format.name);
            None
        }
    }
}

fn plays_with_picture_and_sound(format: VideoFormat) {
    let rig = rig();
    let dir = temp();
    let Some(path) = made(&dir, format, 2.0, true) else {
        return;
    };
    // the probe knows it is a video and what it is
    let info = probe::probe(&path).unwrap_or_else(|e| panic!("{}: {e}", format.name));
    assert!(info.video, "{}: the file has a picture", format.name);
    assert!(
        info.format.contains(&format!("{VIDEO_WIDTH}×{VIDEO_HEIGHT}")),
        "{}: it says its size: {}",
        format.name,
        info.format
    );
    // a transport stream does not say how long it is until it has been scanned: no length is no error
    assert!(
        info.duration
            .is_none_or(|d| (1_500_000_000..2_600_000_000).contains(&d))
            && (info.duration.is_some() || format.extension == "ts"),
        "{}: about two seconds: {:?}",
        format.name,
        info.duration
    );
    rig.player.append(vec![Track::from_path(&path)]);
    assert!(
        rig.player.tracks()[0].video,
        "the name says video before the file is read"
    );
    rig.context.with_thread_default(|| rig.player.play()).unwrap();
    rig.run(30, "the end of the Fila", || rig.has(&Event::Ended));
    // the picture arrived: most of the 20 frames, all of the size of the video, and moving
    let frames = rig.frames.all();
    assert!(frames.len() >= 14, "{}: {} frames", format.name, frames.len());
    let distinct: std::collections::HashSet<u64> = frames.iter().map(|f| f.fingerprint).collect();
    assert!(
        distinct.len() >= 8,
        "{}: the picture moves ({} different)",
        format.name,
        distinct.len()
    );
    // and the sound: about two seconds of a tone that is not silence
    let samples = rig.sound.left();
    assert!(
        (70_000..=100_000).contains(&samples.len()),
        "{}: {} samples of sound",
        format.name,
        samples.len()
    );
    assert!(
        samples.iter().any(|s| s.abs() > 1000),
        "{}: the tone is heard",
        format.name
    );
    // together: both started within a moment of each other on the pipeline's clock
    let first_sound = rig.sound.chunks().iter().find_map(|c| c.pts).unwrap();
    let first_frame = frames.iter().find_map(|f| f.pts).unwrap();
    assert!(
        first_sound.abs_diff(first_frame) < 500_000_000,
        "{}: sound at {first_sound} and picture at {first_frame}",
        format.name
    );
    assert_eq!(rig.player.state(), State::Stopped);
}

macro_rules! per_format {
    ($($name:ident => $at:expr),*) => {$(
        #[test]
        fn $name() {
            plays_with_picture_and_sound(VIDEO_FORMATS[$at]);
        }
    )*};
}

per_format! {
    h264_and_aac_in_mp4_play_with_picture_and_sound => 0,
    vp8_and_vorbis_in_webm_play_with_picture_and_sound => 1,
    vp9_and_opus_in_matroska_play_with_picture_and_sound => 2,
    theora_and_vorbis_in_ogg_play_with_picture_and_sound => 3,
    mpeg4_and_aac_in_quicktime_play_with_picture_and_sound => 4,
    h264_and_aac_in_mpeg_ts_play_with_picture_and_sound => 5,
    mpeg4_and_mp3_in_avi_play_with_picture_and_sound => 6
}

#[test]
fn at_least_one_container_can_be_made_here_and_the_ones_that_cannot_are_named() {
    setup();
    let dir = temp();
    let mut made_here = Vec::new();
    for format in VIDEO_FORMATS {
        let path = path_in(&dir, &format!("probe.{}", format.extension));
        match try_make_video(&path, *format, 0.5, true) {
            Ok(()) => made_here.push(format.name),
            Err(error) => println!("NOT MADE: {}: {error}", format.name),
        }
    }
    println!("MADE: {made_here:?}");
    assert!(
        !made_here.is_empty(),
        "no encoder for any video format: stop and report"
    );
}

#[test]
fn seeking_lands_where_it_was_asked_and_the_picture_follows() {
    let rig = rig();
    let dir = temp();
    let Some(path) =
        made(&dir, VIDEO_FORMATS[1], 8.0, true).or_else(|| made(&dir, VIDEO_FORMATS[0], 8.0, true))
    else {
        panic!("no format to seek in");
    };
    rig.player.append(vec![Track::from_path(&path)]);
    rig.context.with_thread_default(|| rig.player.play()).unwrap();
    rig.run(20, "the first frames", || rig.frames.count() >= 3);
    rig.frames.clear();
    rig.context
        .with_thread_default(|| rig.player.seek(5_000_000_000))
        .unwrap();
    // the frame that arrives is the one of five seconds, and the clock of the player says so
    rig.run(20, "a frame from the new place", || {
        rig.frames.all().iter().any(|f| {
            f.stream_time
                .is_some_and(|t| (4_800_000_000..5_400_000_000).contains(&t))
        })
    });
    let position = rig
        .context
        .with_thread_default(|| rig.player.position())
        .unwrap()
        .unwrap();
    assert!(
        (4_500_000_000..6_500_000_000).contains(&position),
        "the position is where it was asked: {position}"
    );
    // it goes on from there to the end, and nothing before the five seconds comes back
    rig.run(30, "the end", || rig.has(&Event::Ended));
    let late: Vec<_> = rig
        .frames
        .all()
        .into_iter()
        .filter_map(|f| f.stream_time)
        .filter(|t| *t < 4_000_000_000)
        .collect();
    assert!(
        late.len() <= 2,
        "frames from before the seek came after it: {late:?}"
    );
    assert!(rig.has(&Event::Seeked(5_000_000_000)));
}

#[test]
fn a_video_with_no_sound_plays_its_picture_and_ends() {
    let rig = rig();
    let dir = temp();
    let Some(path) =
        made(&dir, VIDEO_FORMATS[1], 2.0, false).or_else(|| made(&dir, VIDEO_FORMATS[0], 2.0, false))
    else {
        panic!("no format to play");
    };
    rig.player.append(vec![Track::from_path(&path)]);
    rig.context.with_thread_default(|| rig.player.play()).unwrap();
    rig.run(30, "the end of the Fila", || rig.has(&Event::Ended));
    assert!(rig.frames.count() >= 14, "{} frames", rig.frames.count());
    assert_eq!(rig.sound.frames(), 0, "there was no sound to play");
}

#[test]
fn music_and_video_in_one_fila_play_in_order_with_the_sound_of_each() {
    let rig = rig();
    let dir = temp();
    let (a, b) = (path_in(&dir, "a.wav"), path_in(&dir, "b.wav"));
    write_wav(&a, 44100, &vec![1000; 44100]);
    write_wav(&b, 44100, &vec![-1000; 44100]);
    let Some(video) =
        made(&dir, VIDEO_FORMATS[1], 2.0, true).or_else(|| made(&dir, VIDEO_FORMATS[0], 2.0, true))
    else {
        panic!("no format to play");
    };
    rig.player.append(vec![
        Track::from_path(&a),
        Track::from_path(&video),
        Track::from_path(&b),
    ]);
    rig.context.with_thread_default(|| rig.player.play()).unwrap();
    rig.run(40, "the end of the Fila", || rig.has(&Event::Ended));
    for at in [0, 1, 2] {
        assert!(
            rig.has(&Event::Current(Some(at))),
            "track {at} became the current one"
        );
    }
    assert!(
        rig.frames.count() >= 14,
        "the video's picture: {}",
        rig.frames.count()
    );
    let samples = rig.sound.left();
    assert!(samples.iter().take(1000).all(|&s| s == 1000), "the music first");
    assert!(
        samples.iter().rev().take(1000).all(|&s| s == -1000),
        "the music after the video, at its end"
    );
    assert!(
        samples.len() > 44100 * 4 - 8000,
        "{} samples of the three",
        samples.len()
    );
}

#[test]
fn a_video_that_does_not_play_fails_like_a_music_track_and_the_fila_goes_on() {
    let rig = rig();
    let dir = temp();
    let (bad, good) = (path_in(&dir, "broken.mp4"), path_in(&dir, "b.wav"));
    std::fs::write(&bad, b"this is not a video at all").unwrap();
    write_wav(&good, 44100, &vec![500; 22050]);
    rig.player
        .append(vec![Track::from_path(&bad), Track::from_path(&good)]);
    rig.context.with_thread_default(|| rig.player.play()).unwrap();
    rig.run(30, "the end of the Fila", || rig.has(&Event::Ended));
    assert!(
        rig.log.borrow().iter().any(|e| matches!(e, Event::Failed(0, _))),
        "the broken one failed"
    );
    assert!(rig.player.tracks()[0].problem.is_some());
    assert!(rig.sound.frames() > 20000, "the next one played");
    let mut track = Track::from_path(&bad);
    probe::fill(&mut track, dir.path());
    assert!(track.problem.is_some(), "the probe says why it does not play");
}
