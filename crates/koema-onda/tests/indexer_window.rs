//! The window, and what the person opens, while the folders of the library are read: a private Broadway display, no
//! window on any real screen, no sound.

mod common;

use std::time::{Duration, Instant};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    indexer::Indexer,
    look::Look,
    player::{Player, State},
    ui::Ui,
};

#[test]
fn the_window_and_what_is_opened_do_not_wait_for_the_library() {
    setup();
    let broadway = Broadway::start(108);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let (sink, capture) = sink();
    let player = Player::new(sink).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    pump(&context, 500);

    let dir = temp();
    let music = path_in(&dir, "home/Música");
    std::fs::create_dir_all(&music).unwrap();
    let model = path_in(&dir, "model.flac");
    make_tone(&model, FORMATS[0], 5.0, 440, "");
    for at in 0..3000 {
        std::fs::copy(&model, music.join(format!("{at:04}.flac"))).unwrap();
    }
    let song = path_in(&dir, "aberta.flac");
    make_tone(&song, FORMATS[0], 30.0, 440, "");

    // from the asking to the sound, and the longest turn of the window meanwhile
    let open = || {
        player.clear();
        pump(&context, 200);
        capture.clear();
        let asked = Instant::now();
        let mut longest = Duration::ZERO;
        ui.open_paths(std::slice::from_ref(&song), true);
        while capture.frames() == 0 {
            assert!(asked.elapsed() < Duration::from_secs(20), "it plays");
            let turn = Instant::now();
            context.iteration(false);
            longest = longest.max(turn.elapsed());
            std::thread::sleep(Duration::from_millis(1));
        }
        (asked.elapsed(), longest)
    };
    // the middle one of five: a loaded computer makes one of them long
    let middle = || {
        let mut times: Vec<_> = (0..5).map(|_| open()).collect();
        times.sort();
        let longest = times.iter().map(|(_, longest)| *longest).max().unwrap();
        (times[2].0, longest)
    };
    let (alone, _) = middle();
    let indexer = Indexer::start(&path_in(&dir, "data"), &path_in(&dir, "home"), &[music]);
    pump(&context, 500);
    let (with, longest) = middle();
    // and the song goes on whole while the library is read
    pump(&context, 3000);
    assert_eq!(player.state(), State::Playing);
    assert!(player.tracks()[0].problem.is_none());
    let left = capture.left();
    assert!(left.len() > 44100 * 2, "{} frames", left.len());
    // a tone has no stretch of silence: a hole would be one
    let hole = left.iter().fold((0, 0), |(run, most), &sample| {
        let run = if sample.abs() < 50 { run + 1 } else { 0 };
        (run, most.max(run))
    });
    assert!(hole.1 < 100, "{} frames of silence", hole.1);
    assert!(indexer.report().is_none(), "the library was still being read");
    println!("to the sound: {alone:?} alone, {with:?} with the reading; the longest turn {longest:?}");
    assert!(
        with < alone + Duration::from_millis(250),
        "{alone:?} alone, {with:?} with the reading"
    );
    assert!(
        longest < Duration::from_millis(500),
        "a turn of the window took {longest:?}"
    );
}
