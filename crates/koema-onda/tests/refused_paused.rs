//! A pause while the question about the tracks the device does not take is on the screen, and then "Pular estas" in each
//! of its ways: the next song waits, and a desktop's media widget sees it so. On a private display of GTK's own, a
//! private bus, and a device of the test's own.

mod common;

use common::{refused::scene, *};
use glib::{VariantDict, variant::ToVariant};
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    mpris::{self, Hooks, Service},
    player::{Repeat, State},
};

/// What the person does with the question.
type Way = fn(&koema_onda::ui::refused::Asking);

fn escape(window: &gtk::Window) {
    let all = window.observe_controllers();
    let keys = (0..all.n_items())
        .filter_map(|at| all.item(at).and_downcast::<gtk::EventControllerKey>())
        .next()
        .expect("the window listens to keys");
    let nothing_held = gtk::gdk::ModifierType::empty();
    assert!(keys.emit_by_name::<bool>("key-pressed", &[&gtk::gdk::Key::Escape, &0u32, &nothing_held]));
}

#[test]
fn a_pause_at_the_question_holds_when_the_refused_songs_are_skipped() {
    setup();
    let broadway = Broadway::start(182);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let s = scene(&app, &Look::new(true), (1000, 700));
    let bus = Bus::start("refused-paused");
    let hooks = Hooks {
        raise: Box::new(|| {}),
        quit: Box::new(|| {}),
        open: Box::new(|_| {}),
    };
    let _service = Service::start(&bus.connect(), &s.player, hooks).unwrap();
    let client = bus.connect();
    let call = |interface: &str, method: &str, args: Option<glib::Variant>| {
        let call = client.call_future(
            Some(mpris::BUS_NAME),
            mpris::PATH,
            interface,
            method,
            args.as_ref(),
            None,
            gio::DBusCallFlags::NONE,
            3000,
        );
        s.context.block_on(call).unwrap()
    };
    let told = || {
        let all = call(mpris::PROPERTIES, "GetAll", Some((mpris::PLAYER,).to_variant()));
        let all = VariantDict::new(Some(&all.child_value(0)));
        let song = all.lookup_value("Metadata", None).unwrap();
        let title = VariantDict::new(Some(&song))
            .lookup::<String>("xesam:title")
            .unwrap();
        (
            all.lookup::<String>("PlaybackStatus").unwrap().unwrap(),
            title.unwrap_or_default(),
            all.lookup::<i64>("Position").unwrap().unwrap(),
        )
    };
    let given = || s.device.0.lock().unwrap().len();
    // the question is on the screen, about the song `at`; and nothing was answered for this Fila before
    let fila = s.player.tracks();
    let ask = |songs: &[usize], at: usize, repeat: Repeat| {
        s.player.stop();
        s.player.clear();
        s.player
            .append(songs.iter().map(|at| fila[*at].clone()).collect());
        s.player.set_repeat(repeat);
        s.player.play_index(at);
        wait(&s.context, 20, "the question", || s.ui.asking().is_some());
    };
    choose_exclusive(&s.ui);
    s.player.play();
    wait(&s.context, 20, "the volume warning", || s.ui.warning().is_some());
    s.ui.warning().unwrap().go.emit_clicked();
    wait(&s.context, 20, "the device says what it takes", || given() > 0);

    let all: Vec<usize> = (0..fila.len()).collect();
    let ways: [(&str, Way); 3] = [
        ("Escape", |asking| escape(&asking.window)),
        ("the button of the title bar", |asking| asking.window.close()),
        ("Pular estas", |asking| asking.skip.emit_clicked()),
    ];
    for (name, skip) in ways {
        for repeat in [Repeat::Off, Repeat::Queue] {
            // with no pause before, the next one sounds
            ask(&all, 4, repeat);
            let before = given();
            skip(&s.ui.asking().unwrap());
            wait(&s.context, 20, "the next one sounds", || given() > before);
            assert_eq!(s.player.current(), Some(6), "{name}");

            // paused by the desktop's key, it waits at its beginning
            ask(&all, 4, repeat);
            call(mpris::PLAYER, "Pause", None);
            let before = given();
            skip(&s.ui.asking().unwrap());
            pump(&s.context, 500);
            assert!(s.ui.asking().is_none());
            assert_eq!(
                (s.player.state(), s.player.current()),
                (State::Paused, Some(6)),
                "{name}"
            );
            assert_eq!(
                (given(), s.shared.frames()),
                (before, 0),
                "{name}: nothing sounds"
            );
            assert_eq!(
                told(),
                ("Paused".to_owned(), "Mapa de Estrelas".to_owned(), 0),
                "{name}"
            );
            // and sounds when it is asked for
            call(mpris::PLAYER, "PlayPause", None);
            wait(&s.context, 20, "it sounds", || given() > before);
            assert_eq!((s.player.state(), s.player.current()), (State::Playing, Some(6)));
        }

        // the refused one is the last: the Fila ends, or goes round and waits
        ask(&[0, 4], 1, Repeat::Off);
        call(mpris::PLAYER, "Pause", None);
        let before = given();
        skip(&s.ui.asking().unwrap());
        pump(&s.context, 500);
        assert_eq!(
            (s.player.state(), given()),
            (State::Stopped, before),
            "{name}: the Fila ends"
        );
        ask(&[0, 4], 1, Repeat::Queue);
        call(mpris::PLAYER, "Pause", None);
        let before = given();
        skip(&s.ui.asking().unwrap());
        pump(&s.context, 500);
        assert_eq!(
            (s.player.state(), s.player.current(), given()),
            (State::Paused, Some(0), before),
            "{name}"
        );
    }

    // the one key for both, and the button of the bar, play there: nothing sounds, so there is nothing to pause
    let plays: [&dyn Fn(); 2] = [&|| drop(call(mpris::PLAYER, "PlayPause", None)), &|| {
        s.ui.bar.play.emit_clicked()
    }];
    for play in plays {
        ask(&all, 4, Repeat::Off);
        call(mpris::PLAYER, "Pause", None);
        play();
        wait(&s.context, 20, "the question again", || s.ui.asking().is_some());
        let before = given();
        s.ui.asking().unwrap().skip.emit_clicked();
        wait(&s.context, 20, "the next one sounds", || given() > before);
    }
}
