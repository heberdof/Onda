//! The exclusive mode turned off, or the Fila gone through, with the question about the tracks the device does not take
//! on the screen: its window goes, and that is no answer. On a private display of GTK's own; a device of the test's own.

mod common;

use common::{refused::scene, *};
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, player::State};

#[test]
fn the_question_goes_with_the_mode_and_with_the_fila_and_counts_as_no_answer() {
    setup();
    let broadway = Broadway::start(173);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let s = scene(&app, &Look::new(true), (1000, 700));
    // the song sounds in the shared mode, and the device does not take it
    let sounds = |at: usize| {
        choose_shared(&s.ui);
        s.player.play_index(at);
        wait(&s.context, 20, "it sounds", || s.shared.frames() > 22050);
        choose_exclusive(&s.ui);
        if let Some(warning) = s.ui.warning() {
            warning.go.emit_clicked();
        }
        wait(&s.context, 20, "the question", || s.ui.asking().is_some());
        s.shared.clear();
    };
    sounds(4);
    choose_shared(&s.ui);
    assert!(s.ui.asking().is_none(), "its window goes with the mode");
    assert_eq!(s.player.refusal_answer(), None, "which is not an answer");
    assert_eq!((s.player.state(), s.player.current()), (State::Playing, Some(4)));
    wait(&s.context, 20, "it sounds again", || s.shared.frames() > 4410);

    // past the last song: the Fila is over
    s.player.stop();
    let one = s.player.tracks()[4].clone();
    s.player.clear();
    s.player.append(vec![one]);
    sounds(0);
    s.player.next();
    assert!(s.ui.asking().is_none(), "its window goes with the Fila");
    assert_eq!(
        (s.player.refusal_answer(), s.player.state()),
        (None, State::Stopped)
    );
}
