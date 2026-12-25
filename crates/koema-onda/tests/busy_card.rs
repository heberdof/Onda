//! What the window shows when the person goes on after a pause and another program has the card: the
//! place in the song stays on the bar, and the person is told. A private display, a private bus with a
//! make-believe sound server, a device of the test's own, no sound.

mod common;

use common::{
    holding::Holding,
    server::{Answer, Fake},
    *,
};
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    config::Settings,
    look::Look,
    player::{Player, State},
    probe,
    track::Track,
    ui::Ui,
};

#[test]
fn the_bar_keeps_the_place_and_the_person_is_told_while_another_program_has_the_card() {
    setup();
    let broadway = Broadway::start(94);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let bus = Bus::start("busy");
    let server = Fake::start(&bus, 4091, Answer::Yes);
    let (sink, shared) = sink();
    let player = Player::new(sink).unwrap();
    let device = Holding::default();
    let made = device.clone();
    player.set_output_factory(move |_| Box::new(made.clone()));
    player.configure_exclusive(
        Settings {
            device: Some("hw:4091".to_owned()),
            dop: false,
        },
        Some(bus.connect()),
    );
    let dir = temp();
    let path = path_in(&dir, "a.wav");
    write_wav(&path, 44100, &vec![500; 44100 * 20]);
    let mut track = Track::from_path(&path);
    probe::fill(&mut track, &dir.path().join("cache"));
    player.append(vec![track]);
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1280, 800);
    ui.window.present();

    player.set_exclusive(true);
    player.confirm_exclusive();
    player.play();
    let mut left = 3 * 44100;
    wait(&context, 20, "three seconds are heard", || {
        left -= device.play(left);
        left == 0
    });
    let shows = |time: &str| ui.bar.elapsed.text() == time;
    wait(&context, 20, "the bar at three seconds", || shows("0:03"));
    player.pause();
    wait(&context, 20, "the server has the card again", || {
        server.retaken.get() > 0
    });

    server.answer.set(Answer::No);
    player.play();
    wait(&context, 20, "the person is told", || {
        ui.fila.notice_text().contains("em uso por outro programa")
    });
    // for longer than the bar takes to look at the player again
    pump(&context, 700);
    assert_eq!(ui.bar.elapsed.text(), "0:03");
    assert_eq!(ui.bar.total.text(), "0:20");
    assert!((ui.bar.position.value() - 3.0).abs() < 0.01);
    assert!(ui.bar.position.is_sensitive(), "the bar can be moved meanwhile");
    assert_eq!(player.state(), State::Paused);

    server.answer.set(Answer::Yes);
    player.play();
    let mut left = 2 * 44100;
    wait(&context, 20, "two seconds more are heard", || {
        left -= device.play(left);
        left == 0
    });
    wait(&context, 20, "the bar at five seconds", || shows("0:05"));
    assert!(marked(ui.window.upcast_ref()), "the row of the song that plays");

    // the card is refused to a song that starts: nothing plays, and no row says that it does
    player.stop();
    wait(&context, 20, "the server has the card again", || {
        server.retaken.get() > 1
    });
    server.answer.set(Answer::No);
    player.play_index(0);
    wait(&context, 20, "the person is told", || {
        ui.fila.notice_text().contains("em uso por outro programa") && player.state() == State::Stopped
    });
    pump(&context, 200);
    assert!(!marked(ui.window.upcast_ref()), "nothing plays");
    assert_eq!(shared.frames(), 0);
    ui.window.close();
}

/// Whether a row under `widget` is marked as the one that plays.
fn marked(widget: &gtk::Widget) -> bool {
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if widget.has_css_class("faixa-atual") || marked(&widget) {
            return true;
        }
        child = widget.next_sibling();
    }
    false
}
