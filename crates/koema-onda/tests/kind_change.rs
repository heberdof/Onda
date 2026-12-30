//! A track whose kind (music or video) turns out different from what its name said, while it plays.
//! The name is a guess until the file has been read; the pipeline is built from the guess. These tests
//! make files of the other kind than their names, play them through the window's own picture sink (GTK's,
//! on its private display) and check that nothing hangs and that what is shown is what plays.
//!
//! One test function: GTK lives in one thread, and this binary has one display. A watchdog ends the
//! binary, saying so, if the main loop stops answering: a hang is a failure, not a stuck suite.

mod common;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use common::*;
use gstreamer::prelude::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::{Player, State},
    ui::{Page, Ui},
};

/// Ends the whole test binary, loudly, if it is not told to stop within `seconds`.
fn watchdog(seconds: u64) -> Arc<AtomicBool> {
    let done = Arc::new(AtomicBool::new(false));
    let flag = done.clone();
    std::thread::spawn(move || {
        for _ in 0..seconds * 10 {
            std::thread::sleep(Duration::from_millis(100));
            if flag.load(Ordering::SeqCst) {
                return;
            }
        }
        eprintln!("HANG: the main loop did not answer for {seconds} seconds");
        std::process::exit(101);
    });
    done
}

fn clip(dir: &tempfile::TempDir, name: &str, seconds: f64) -> PathBuf {
    for format in [VIDEO_FORMATS[1], VIDEO_FORMATS[0]] {
        let made = path_in(dir, &format!("made.{}", format.extension));
        if try_make_video(&made, format, seconds, true).is_ok() {
            let path = path_in(dir, name);
            std::fs::rename(&made, &path).unwrap();
            return path;
        }
    }
    panic!("no format to make a video in");
}

#[test]
fn a_track_whose_kind_is_not_what_its_name_says_plays_as_what_it_is() {
    setup();
    // SAFETY: nothing else is running yet in this process.
    unsafe { std::env::set_var("GSETTINGS_BACKEND", "memory") };
    let broadway = Broadway::start(40);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaKindTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let (audio, sound) = sink();
    let player = Player::new(audio).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1000, 700);
    ui.window.present();
    pump(&context, 600);
    let dir = temp();

    // 1. a file named like a video that has only sound, then a music track: the case that hung
    let done = watchdog(90);
    let sound_only = path_in(&dir, "sound-only.mp4");
    make_tone(&sound_only, FORMATS[6], 3.0, 440, "");
    let next = path_in(&dir, "next.wav");
    write_wav(&next, 44100, &vec![800; 44100 * 2]);
    ui.open_paths(&[sound_only.clone(), next.clone()], true);
    wait_opened(&ui);
    wait(&context, 40, "the second track plays after the first", || {
        pump(&context, 20);
        player.current() == Some(1) && player.position().is_some_and(|at| at > 500_000_000)
    });
    assert_eq!(player.state(), State::Playing);
    // music plays in a pipeline with no picture in it, whatever it was built as at first
    let flags = player.playbin().property_value("flags");
    let flags = glib::Value::serialize(&flags)
        .map(|text| text.to_string())
        .unwrap_or_default();
    assert!(
        !flags.contains("video"),
        "the music track plays in a pipeline with a picture chain: flags {flags}"
    );
    assert!(
        !player.tracks()[0].video,
        "the probe knows the file has no picture"
    );
    assert_ne!(
        ui.current_page(),
        Page::Video,
        "the window is not left on the page of a video"
    );
    assert!(!ui.is_keeping_awake(), "music: no request for the screen");
    assert!(sound.frames() > 0, "sound arrived");
    player.stop();
    player.clear();
    sound.clear();
    pump(&context, 300);
    done.store(true, Ordering::SeqCst);

    // 2. a video named like sound, started at once, before the file is read: the picture comes
    let done = watchdog(90);
    let video = clip(&dir, "really-a-video.flac", 20.0);
    ui.open_paths(&[video.clone()], true);
    wait_opened(&ui);
    assert!(
        !player.tracks()[0].video,
        "the name says sound until the file is read"
    );
    wait(&context, 40, "the picture reaches the window", || {
        pump(&context, 20);
        ui.video.picture_size().is_some()
    });
    assert_eq!(ui.video.picture_size(), Some((VIDEO_WIDTH, VIDEO_HEIGHT)));
    assert_eq!(ui.current_page(), Page::Video);
    assert_eq!(player.state(), State::Playing);
    player.stop();
    player.clear();
    pump(&context, 300);
    done.store(true, Ordering::SeqCst);
}
