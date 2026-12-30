//! The Fila drawn while the files of a long list are read: the window goes on answering. On a private display,
//! no window on any real screen, no sound.

mod common;
mod widgets;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, m3u::MAX_NAMED, player::Player, ui::Ui};
use std::time::{Duration, Instant};
use widgets::*;

/// For how long this thread had the processor while it did `work`: a loaded computer does not make it longer, as it
/// does the time of the clock.
fn busy(work: impl FnOnce()) -> Duration {
    let had = || {
        let told = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
        Duration::from_nanos(told.split(' ').next().unwrap().parse().unwrap())
    };
    let before = had();
    work();
    had() - before
}

#[test]
fn only_the_rows_that_change_are_drawn_again_while_the_longest_list_is_read() {
    setup();
    let broadway = Broadway::start(96);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1000, 600);
    ui.window.present();
    pump(&context, 500);
    let dir = temp();
    write_wav(&path_in(&dir, "a.wav"), 44100, &[300; 441]);
    let list = path_in(&dir, "lista.m3u");
    let count = std::env::var("ONDA_LIST").map_or(MAX_NAMED, |count| count.parse().unwrap());
    std::fs::write(&list, "a.wav\n".repeat(count)).unwrap();
    let start = Instant::now();
    ui.open_paths(&[list], false);
    // the turn in which the list goes to the Fila is one of those measured
    let mut longest = Duration::ZERO;
    while player.is_empty() || !player.tracks().iter().all(|track| track.read) {
        assert!(start.elapsed().as_secs() < 300, "the files are read");
        longest = longest.max(busy(|| {
            context.iteration(false);
        }));
        std::thread::sleep(Duration::from_millis(1));
    }
    println!(
        "{count} songs, read in {:?}, the longest turn {longest:?} of work",
        start.elapsed()
    );
    // measured: 0.3 s; 4 s when the window was told of each song by itself, and minutes when it also
    // drew every row again
    let most = Duration::from_secs(2);
    assert!(
        longest > Duration::ZERO,
        "this system counts the work of a thread"
    );
    assert!(longest < most, "the window worked for {longest:?} in one turn");

    let before = fila_lines(&ui.window);
    assert_eq!(fila_length(&ui.window), count);
    let made = before.len();
    assert!(
        (2..=300).contains(&made),
        "only the rows near the screen are made: {made}"
    );
    player.update(player.tracks()[1].id, |track| track.title = "Outra".into());
    let after = fila_lines(&ui.window);
    assert_eq!((after.len(), fila_length(&ui.window)), (made, count));
    let changed: Vec<_> = (0..made).filter(|&at| before[at] != after[at]).collect();
    assert_eq!(changed, [1]);
}
