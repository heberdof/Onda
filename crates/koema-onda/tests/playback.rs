//! The player, through a sink of the test that keeps the samples: no sound leaves the process.

mod common;

use std::{cell::RefCell, rc::Rc};

use common::*;
use koema_onda::{
    player::{Event, Player, State},
    track::Track,
};

fn player_with_log() -> (glib::MainContext, Player, Capture, Rc<RefCell<Vec<Event>>>) {
    setup();
    let context = glib::MainContext::new();
    let (sink, capture) = sink();
    let (player, log) = context
        .with_thread_default(|| {
            let player = Player::new(sink).unwrap();
            let log = Rc::new(RefCell::new(Vec::new()));
            let into = log.clone();
            player.connect(move |event| into.borrow_mut().push(event.clone()));
            (player, log)
        })
        .unwrap();
    (context, player, capture, log)
}

fn has(log: &Rc<RefCell<Vec<Event>>>, event: &Event) -> bool {
    log.borrow().contains(event)
}

#[test]
fn two_tracks_in_a_row_play_with_no_gap_between_them() {
    let (context, player, capture, log) = player_with_log();
    let dir = temp();
    // 0.6 s of a constant level, then 0.6 s of another: any silence, loss or overlap at the joint shows
    let frames = (RATE as usize) * 6 / 10;
    let (a, b) = (path_in(&dir, "a.wav"), path_in(&dir, "b.wav"));
    write_wav(&a, RATE as u32, &vec![1000; frames]);
    write_wav(&b, RATE as u32, &vec![-1000; frames]);
    player.append(vec![Track::from_path(&a), Track::from_path(&b)]);
    context
        .with_thread_default(|| {
            player.play();
            wait(&context, 20, "the end of the Fila", || has(&log, &Event::Ended));
        })
        .unwrap();
    let samples = capture.left();
    assert_eq!(samples.len(), frames * 2, "not one sample lost or added");
    assert!(
        samples[..frames].iter().all(|&s| s == 1000),
        "the first track, untouched"
    );
    assert!(
        samples[frames..].iter().all(|&s| s == -1000),
        "the second follows at once, with no silence"
    );
    // the clock of the stream goes on across the joint: each buffer starts where the last ended
    let chunks = capture.chunks();
    for pair in chunks.windows(2) {
        let end = pair[0].pts.unwrap() + pair[0].duration.unwrap();
        let start = pair[1].pts.unwrap();
        assert!(
            start.abs_diff(end) < 100_000,
            "a jump of {} ns in the stream",
            start.abs_diff(end)
        );
    }
    assert!(
        log.borrow().contains(&Event::Current(Some(1))),
        "the second track became the current one"
    );
}

#[test]
fn consecutive_tracks_of_the_same_format_also_follow_each_other_without_a_gap_in_flac() {
    let (context, player, capture, log) = player_with_log();
    let dir = temp();
    let flac = FORMATS[0];
    let (a, b) = (path_in(&dir, "a.flac"), path_in(&dir, "b.flac"));
    make_tone(&a, flac, 0.8, 440, "");
    make_tone(&b, flac, 0.8, 440, "");
    player.append(vec![Track::from_path(&a), Track::from_path(&b)]);
    context
        .with_thread_default(|| {
            player.play();
            wait(&context, 20, "the end of the Fila", || has(&log, &Event::Ended));
        })
        .unwrap();
    let chunks = capture.chunks();
    let total = capture.frames();
    assert!(
        total.abs_diff(2 * (RATE as usize) * 8 / 10) < 2048,
        "both tracks whole: {total} frames"
    );
    for pair in chunks.windows(2) {
        let end = pair[0].pts.unwrap() + pair[0].duration.unwrap();
        assert!(pair[1].pts.unwrap().abs_diff(end) < 100_000);
    }
}

#[test]
fn every_format_of_the_request_that_this_machine_makes_plays() {
    let dir = temp();
    for format in FORMATS {
        let (context, player, capture, log) = player_with_log();
        let path = path_in(&dir, &format!("tone.{}", format.extension));
        make_tone(&path, *format, 0.6, 440, "title=Tom,artist=Teste");
        player.append(vec![Track::from_path(&path)]);
        context
            .with_thread_default(|| {
                player.play();
                wait(&context, 20, &format!("{} to end", format.name), || {
                    has(&log, &Event::Ended)
                });
            })
            .unwrap();
        let samples = capture.left();
        assert!(
            samples.len().abs_diff((RATE as usize) * 6 / 10) < 4410,
            "{}: {} frames",
            format.name,
            samples.len()
        );
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak > 5000, "{} sounds: peak {peak}", format.name);
        assert!(
            !log.borrow().iter().any(|e| matches!(e, Event::Failed(..))),
            "{} did not fail",
            format.name
        );
    }
}

#[test]
fn the_controls_move_the_player_and_the_position_and_volume_follow() {
    let (context, player, capture, log) = player_with_log();
    let dir = temp();
    let wav = FORMATS[1];
    let paths: Vec<_> = (0..3).map(|n| path_in(&dir, &format!("t{n}.wav"))).collect();
    for path in &paths {
        make_tone(path, wav, 4.0, 330, "");
    }
    player.append(paths.iter().map(|p| Track::from_path(p)).collect());
    context
        .with_thread_default(|| {
            assert_eq!(player.state(), State::Stopped);
            player.play();
            assert_eq!(player.state(), State::Playing);
            wait(&context, 10, "sound", || capture.frames() > 4000);
            let duration = player.duration().expect("the duration is known while it plays");
            assert!(
                duration.abs_diff(4_000_000_000) < 100_000_000,
                "duration {duration}"
            );
            // pause keeps the position and the sink stops receiving
            player.pause();
            assert_eq!(player.state(), State::Paused);
            std::thread::sleep(std::time::Duration::from_millis(300));
            context.iteration(false);
            let frozen = capture.frames();
            let at = player.position().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(400));
            assert_eq!(capture.frames(), frozen, "no sound while paused");
            assert!(player.position().unwrap().abs_diff(at) < 50_000_000);
            // seek
            player.seek(2_500_000_000);
            assert!(has(&log, &Event::Seeked(2_500_000_000)));
            player.play();
            wait(&context, 10, "the seek", || {
                player.position().is_some_and(|p| p >= 2_500_000_000)
            });
            assert!(player.position().unwrap() < 3_500_000_000);
            // volume is the program's own, from 0 to 1
            player.set_volume(0.25);
            assert!((player.volume() - 0.25).abs() < 1e-9);
            capture.clear();
            // what was already past the volume when it moved has to drain first
            wait(&context, 10, "quiet sound", || capture.frames() > 88200);
            let tail = capture.left();
            let peak = tail[tail.len() - 4000..]
                .iter()
                .map(|s| s.unsigned_abs())
                .max()
                .unwrap();
            assert!(peak < 9000 && peak > 1000, "a quarter of the level, peak {peak}");
            player.set_volume(1.0);
            // next, previous
            player.play_index(0);
            player.next();
            assert_eq!(player.current(), Some(1));
            player.next();
            assert_eq!(player.current(), Some(2));
            assert!(!player.can_go_next());
            player.previous();
            assert_eq!(
                player.current(),
                Some(1),
                "near the start of a track, previous goes back"
            );
            player.stop();
            assert_eq!(player.state(), State::Stopped);
            assert_eq!(player.position(), None);
            // at the end of the Fila: stopped, back at the first track
            player.play_index(2);
            player.seek(3_700_000_000);
            wait(&context, 10, "the end", || has(&log, &Event::Ended));
            assert_eq!(player.state(), State::Stopped);
            assert_eq!(player.current(), Some(0));
        })
        .unwrap();
}

#[test]
fn a_file_that_fails_in_the_middle_of_the_fila_is_said_and_the_fila_goes_on() {
    let (context, player, capture, log) = player_with_log();
    let dir = temp();
    let (good1, bad, good2) = (
        path_in(&dir, "1.wav"),
        path_in(&dir, "2.mp3"),
        path_in(&dir, "3.wav"),
    );
    write_wav(&good1, RATE as u32, &vec![500; 20000]);
    std::fs::write(&bad, b"this is not sound at all, only words").unwrap();
    write_wav(&good2, RATE as u32, &vec![-500; 20000]);
    player.append(vec![
        Track::from_path(&good1),
        Track::from_path(&bad),
        Track::from_path(&good2),
    ]);
    context
        .with_thread_default(|| {
            player.play();
            wait(&context, 20, "the end", || has(&log, &Event::Ended));
        })
        .unwrap();
    let failed: Vec<_> = log
        .borrow()
        .iter()
        .filter_map(|e| match e {
            Event::Failed(at, why) => Some((*at, why.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, 1);
    assert!(!failed[0].1.is_empty(), "the reason is said");
    assert!(player.tracks()[1].problem.is_some());
    assert!(
        capture.left().contains(&-500),
        "the third track played after the failure"
    );
    assert!(capture.left().contains(&500), "and the first before it");
}
