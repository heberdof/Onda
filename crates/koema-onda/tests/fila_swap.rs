//! Another list takes the place of the Fila and the one before comes back, through a sink of the test: no sound.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use koema_onda::{
    opener::Opener,
    player::{Player, State},
    track::Track,
};

const SECOND: u64 = 1_000_000_000;

fn long_tones(dir: &tempfile::TempDir, names: &[&str]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|name| {
            let path = path_in(dir, name);
            write_wav(&path, RATE as u32, &vec![1000; RATE as usize * 20]);
            path
        })
        .collect()
}

/// A track as the library gives it.
fn of_library(path: &Path) -> Track {
    Track {
        of_library: true,
        ..Track::from_path(path)
    }
}

fn titles(player: &Player) -> Vec<String> {
    player.tracks().into_iter().map(|track| track.title).collect()
}

/// Whether the current track is at `place`, or up to 3 seconds past it.
fn near(player: &Player, place: u64) -> bool {
    player
        .position()
        .is_some_and(|at| (place..place + 3 * SECOND).contains(&at))
}

#[test]
fn a_list_takes_the_place_of_the_fila_and_the_one_before_comes_back_where_it_was() {
    setup();
    let context = glib::MainContext::new();
    let dir = temp();
    let paths = long_tones(&dir, &["a.wav", "b.wav", "c.wav", "d.wav", "e.wav", "f.wav"]);
    context
        .with_thread_default(|| {
            let (sink, _capture) = sink();
            let player = Player::new(sink).unwrap();
            let opener = Opener::new(&player, &dir.path().join("cache"), |_| {});
            player.append(paths[..2].iter().map(|path| Track::from_path(path)).collect());
            let list = || paths[2..].iter().map(|path| of_library(path)).collect::<Vec<_>>();
            let playing = |place| {
                let what = format!("{place} ns is reached");
                wait(&context, 10, &what, || {
                    player.state() == State::Playing && near(&player, place)
                });
            };

            // while the second plays, from ten seconds on
            player.play_index(1);
            playing(0);
            player.seek(10 * SECOND);
            playing(10 * SECOND);
            let changes = player.changes();
            let before = player.replace(list(), 2);
            assert_ne!(player.changes(), changes);
            assert_eq!(titles(&player), ["c", "d", "e", "f"]);
            assert_eq!(player.current(), Some(2));
            playing(0);
            // only what plays and what comes next is read
            let read = || player.tracks().iter().map(|track| track.read).collect::<Vec<_>>();
            wait(&context, 10, "the two are read", || {
                read() == [false, false, true, true]
            });
            pump(&context, 500);
            assert_eq!(read(), [false, false, true, true]);
            let changes = player.changes();
            pump(&context, 200);
            assert_eq!(
                player.changes(),
                changes,
                "what is known of a track is no change of the Fila"
            );
            opener.restore(before);
            assert_eq!(titles(&player), ["a", "b"]);
            assert_eq!(player.current(), Some(1));
            playing(10 * SECOND);
            // the files of the ones that came back are read
            wait(&context, 10, "the two are read", || read() == [true, true]);

            // in a pause it comes back in a pause, at the same place, and goes on from there
            player.pause();
            let place = player.position().unwrap();
            let before = player.replace(list(), 0);
            playing(0);
            opener.restore(before);
            assert_eq!((player.state(), player.position()), (State::Paused, Some(place)));
            pump(&context, 500);
            assert_eq!((player.state(), player.position()), (State::Paused, Some(place)));
            player.play();
            playing(place);

            // and stopped, or empty, it comes back stopped, or empty
            player.stop();
            let before = player.replace(list(), 0);
            opener.restore(before);
            assert_eq!((player.state(), player.current()), (State::Stopped, Some(1)));
            player.clear();
            let before = player.replace(list(), 3);
            playing(0);
            opener.restore(before);
            assert_eq!(
                (player.state(), player.current(), player.len()),
                (State::Stopped, None, 0)
            );
        })
        .unwrap();
}

#[test]
fn with_the_shuffle_on_the_chosen_track_is_the_first_and_every_other_comes_once() {
    setup();
    let context = glib::MainContext::new();
    let dir = temp();
    let paths = long_tones(&dir, &["a.wav", "b.wav", "c.wav", "d.wav"]);
    context
        .with_thread_default(|| {
            let (sink, _capture) = sink();
            let player = Player::new(sink).unwrap();
            player.set_shuffle(true);
            player.replace(paths.iter().map(|path| of_library(path)).collect(), 2);
            assert!(player.shuffle());
            let mut heard = vec![player.current().unwrap()];
            while player.can_go_next() && heard.len() < 9 {
                player.next();
                heard.push(player.current().unwrap());
            }
            assert_eq!(heard[0], 2);
            heard.sort();
            assert_eq!(heard, [0, 1, 2, 3]);
        })
        .unwrap();
}
