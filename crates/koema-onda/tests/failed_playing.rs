//! A track that fails while it plays: the window does not wait on GStreamer or on the disk. The reading
//! of the file runs off the main loop, and the message comes, with the right kind, when it is done.

mod common;

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{failure::Failure, look::Look, player::Player, track::Track, ui::Ui};

#[test]
fn the_diagnosis_of_a_failure_in_playback_does_not_hold_the_window() {
    setup();
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    let broadway = Broadway::start(76);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let (sink, _capture) = sink();
    let player = Player::new(sink).unwrap();
    let dir = temp();
    let (one, two) = (path_in(&dir, "um.wav"), path_in(&dir, "dois.wav"));
    write_wav(&one, 44100, &[500; 4000]);
    write_wav(&two, 44100, &[500; 4000]);
    player.append(vec![Track::from_path(&one), Track::from_path(&two)]);
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    pump(&context, 500);

    // a slow diagnosis: the call returns at once, the main loop goes on turning, and the message
    // arrives when the answer does, with its kind, kept on the track
    let turns = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let counter = turns.clone();
    let tick = glib::timeout_add_local(Duration::from_millis(20), move || {
        counter.set(counter.get() + 1);
        glib::ControlFlow::Continue
    });
    ui.fila.say("antes");
    let started = Instant::now();
    ui.failed_while_playing(0, "Stream failed", |_| {
        std::thread::sleep(Duration::from_millis(1500));
        Failure::Damaged
    });
    assert!(
        started.elapsed() < Duration::from_millis(200),
        "the handler waited for the diagnosis: {:?}",
        started.elapsed()
    );
    let before = turns.get();
    pump(&context, 700);
    assert!(
        turns.get() - before >= 10,
        "the main loop kept turning while the diagnosis was pending: {} turns",
        turns.get() - before
    );
    assert_eq!(
        ui.fila.notice_text(),
        "antes",
        "nothing is said before the answer"
    );
    wait(&context, 10, "the message arrives", || {
        pump(&context, 50);
        ui.fila.notice_text() != "antes"
    });
    let said = ui.fila.notice_text();
    assert!(
        said.contains("um") && said.contains("O arquivo está danificado ou incompleto."),
        "{said}"
    );
    pump(&context, 300);
    assert_eq!(
        player.tracks()[0].failure,
        Some(Failure::Damaged),
        "the kind is kept on the track"
    );

    // a track that already carries the kind: said at once, GStreamer and the disk are asked nothing
    player.update(player.tracks()[1].id, |t| t.failure = Some(Failure::NotMedia));
    let asked = std::sync::Arc::new(AtomicBool::new(false));
    let flag = asked.clone();
    ui.failed_while_playing(1, "Could not determine type of stream", move |_| {
        flag.store(true, Ordering::SeqCst);
        Failure::Other
    });
    assert!(
        ui.fila
            .notice_text()
            .contains("Não é um arquivo de som nem de vídeo.")
    );
    pump(&context, 500);
    assert!(
        !asked.load(Ordering::SeqCst),
        "nothing was asked: the kind was there"
    );
    tick.remove();

    // the real way: a file that is bad is played, the player says it failed, and the message comes
    let broken = path_in(&dir, "quebrada.flac");
    let mut bytes = b"fLaC".to_vec();
    bytes.extend((0..4000u32).map(|n| (n.wrapping_mul(2654435761) >> 13) as u8));
    std::fs::write(&broken, bytes).unwrap();
    player.append(vec![Track::from_path(&broken)]);
    ui.fila.say("antes");
    player.play_index(2);
    wait(&context, 20, "the message of the failure", || {
        pump(&context, 50);
        ui.fila.notice_text().contains("quebrada")
    });
    assert!(
        ui.fila
            .notice_text()
            .contains("O arquivo está danificado ou incompleto."),
        "{}",
        ui.fila.notice_text()
    );
    ui.window.destroy();
}
