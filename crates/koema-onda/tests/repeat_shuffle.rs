//! Repeat, shuffle and the jump of ten seconds in the shared mode, through a sink of the test that keeps
//! the samples (the exclusive mode's are in `exclusive.rs`). No sound leaves the process.

mod common;

use std::{cell::RefCell, rc::Rc};

use common::*;
use koema_onda::{
    config::Playback,
    player::{Event, Player, Repeat, State},
    track::Track,
};

fn scene() -> (
    glib::MainContext,
    Player,
    Capture,
    Rc<RefCell<Vec<Event>>>,
    tempfile::TempDir,
) {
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
    (context, player, capture, log, temp())
}

/// A file of `frames` frames at one level, so that what reached the sink says which track it was.
fn level(dir: &tempfile::TempDir, name: &str, frames: usize, level: i16) -> Track {
    let path = path_in(dir, name);
    write_wav(&path, RATE as u32, &vec![level; frames]);
    Track::from_path(&path)
}

#[test]
fn repeating_the_track_plays_it_again_with_no_gap_and_never_the_next() {
    let (context, player, capture, log, dir) = scene();
    let frames = RATE as usize / 4;
    player.append(vec![
        level(&dir, "a.wav", frames, 1000),
        level(&dir, "b.wav", frames, -1000),
    ]);
    player.set_repeat(Repeat::Track);
    context
        .with_thread_default(|| {
            player.play();
            wait(&context, 20, "three plays of the track", || {
                capture.frames() >= 3 * frames
            });
            player.stop();
        })
        .unwrap();
    let samples = capture.left();
    assert!(
        samples.iter().all(|&s| s == 1000),
        "only the first track, again and again"
    );
    assert!(!log.borrow().contains(&Event::Current(Some(1))));
    // "next" still goes to the next track
    assert!(player.can_go_next());
}

#[test]
fn repeating_the_fila_goes_round_and_off_ends_after_the_last_track() {
    let (context, player, capture, log, dir) = scene();
    let frames = RATE as usize / 5;
    player.append(vec![
        level(&dir, "a.wav", frames, 1000),
        level(&dir, "b.wav", frames, -1000),
    ]);
    player.set_repeat(Repeat::Queue);
    context
        .with_thread_default(|| {
            player.play();
            wait(&context, 20, "two rounds", || capture.frames() >= 4 * frames);
            player.stop();
        })
        .unwrap();
    let samples = capture.left();
    let at = |round_slot: usize| samples[round_slot * frames + frames / 2];
    assert_eq!([at(0), at(1), at(2), at(3)], [1000, -1000, 1000, -1000]);
    // off: the Fila ends
    let (context, player, capture, log2, dir) = scene();
    player.append(vec![
        level(&dir, "a.wav", frames, 1000),
        level(&dir, "b.wav", frames, -1000),
    ]);
    context
        .with_thread_default(|| {
            player.play();
            wait(&context, 20, "the end", || log2.borrow().contains(&Event::Ended));
        })
        .unwrap();
    assert_eq!(capture.frames(), 2 * frames);
    let _ = log;
}

#[test]
fn the_shuffle_plays_every_track_once_in_the_drawn_order_and_the_fila_keeps_its_order() {
    let (context, player, capture, log, dir) = scene();
    let frames = RATE as usize / 5;
    let levels = [1000i16, 2000, 3000, 4000, 5000];
    player.append(
        levels
            .iter()
            .enumerate()
            .map(|(n, &l)| level(&dir, &format!("t{n}.wav"), frames, l))
            .collect(),
    );
    let titles: Vec<String> = player.tracks().iter().map(|t| t.title.clone()).collect();
    player.set_shuffle(true);
    context
        .with_thread_default(|| {
            player.play();
            wait(&context, 20, "the end", || log.borrow().contains(&Event::Ended));
        })
        .unwrap();
    let samples = capture.left();
    assert_eq!(samples.len(), 5 * frames, "every track once");
    let heard: Vec<i16> = (0..5).map(|slot| samples[slot * frames + frames / 2]).collect();
    let mut sorted = heard.clone();
    sorted.sort();
    assert_eq!(sorted, levels.to_vec());
    let order: Vec<usize> = log
        .borrow()
        .iter()
        .filter_map(|event| match event {
            Event::Current(Some(at)) => Some(*at),
            _ => None,
        })
        .collect();
    // the track the events named is the one heard
    for (slot, level) in heard.iter().enumerate() {
        assert_eq!(*level, levels[order[slot]], "slot {slot}");
    }
    assert_eq!(
        titles,
        player
            .tracks()
            .iter()
            .map(|t| t.title.clone())
            .collect::<Vec<_>>()
    );
    // turned off, the Fila goes on in its order from the track playing
    player.set_shuffle(false);
    player.play_index(1);
    assert_eq!(player.can_go_next(), true);
    player.stop();
}

#[test]
fn what_the_person_chose_is_written_and_comes_back_and_a_broken_file_is_left_alone() {
    let (_context, player, _capture, log, dir) = scene();
    let home = dir.path().to_path_buf();
    player.set_settings_home(home.clone());
    player.set_repeat(Repeat::Track);
    player.set_shuffle(true);
    assert_eq!(
        Playback::read(&home),
        Playback {
            repeat: Repeat::Track,
            shuffle: true
        }
    );
    assert_eq!(log.borrow().iter().filter(|e| **e == Event::Playback).count(), 2);
    player.set_repeat(Repeat::Track);
    assert_eq!(
        log.borrow().iter().filter(|e| **e == Event::Playback).count(),
        2,
        "no change, no event"
    );
    assert_eq!(player.cycle_repeat(), Repeat::Off);
    assert_eq!(Playback::read(&home).repeat, Repeat::Off);
    // the other settings in the file stay
    let file = home.join("onda").join("config.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{text}\n[exclusive]\ndevice = \"hw:1\"\n")).unwrap();
    player.set_repeat(Repeat::Queue);
    assert!(std::fs::read_to_string(&file).unwrap().contains("hw:1"));
    std::fs::write(&file, "this is not [toml").unwrap();
    player.set_repeat(Repeat::Track);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "this is not [toml");
    assert_eq!(
        Playback::read(&home),
        Playback::default(),
        "a file that cannot be read is off"
    );
}

#[test]
fn ten_seconds_back_and_forward_stay_inside_the_track() {
    let (context, player, _capture, _log, dir) = scene();
    let path = path_in(&dir, "long.wav");
    write_wav(&path, RATE as u32, &vec![500; RATE as usize * 25]);
    player.append(vec![Track::from_path(&path)]);
    context
        .with_thread_default(|| {
            player.play();
            wait(&context, 20, "it plays", || {
                player.position().is_some_and(|p| p > 0)
            });
            player.pause();
            wait(&context, 20, "paused", || player.state() == State::Paused);
            wait(&context, 20, "the length is known", || {
                player.duration().is_some()
            });
            let near = |a: u64, b: u64| a.abs_diff(b) < 400_000_000;
            // where the pipeline says it is once the jump has been made
            let place = || {
                pump(&context, 300);
                player.position().unwrap()
            };
            player.skip(-10);
            assert!(near(place(), 0), "not before the start");
            player.skip(10);
            let ten = place();
            assert!(near(ten, 10_000_000_000), "{ten}");
            player.skip(10);
            player.skip(10);
            assert!(place() <= 25_000_000_000, "not past the end");
            player.seek(20_000_000_000);
            place();
            player.skip(-10);
            let back = place();
            assert!(near(back, 10_000_000_000), "{back}");
        })
        .unwrap();
}
