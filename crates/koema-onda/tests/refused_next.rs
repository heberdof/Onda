//! From one song the device does not take to another, with the question on the screen, and the song it turns out not to
//! take after the answer. On a private display of GTK's own; a device of the test's own.

mod common;
mod widgets;

use common::{refused::scene, *};
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, probe, track::Track, ui::ANNOUNCED};

#[test]
fn the_question_names_the_song_whose_turn_it_is_and_a_refusal_is_told_apart() {
    setup();
    let broadway = Broadway::start(174);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let s = scene(&app, &Look::new(true), (1000, 700));
    s.ask();
    let asking = s.ui.asking().unwrap();
    let texts = || {
        let mut all = Vec::new();
        widgets::walk(asking.window.upcast_ref(), &mut all);
        all.into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
            .map(|label| label.text().to_string())
            .collect::<Vec<_>>()
    };
    let says = |words: &str| texts().iter().any(|text| text.contains(words));
    assert!(says("Varanda Azul") && says("384 kHz"), "{:?}", texts());
    assert!(
        says("a da vez é esta:"),
        "it is not always the first: {:?}",
        texts()
    );

    let on_skip = || {
        let on = gtk::prelude::GtkWindowExt::focus(&asking.window);
        on.as_ref() == Some(asking.skip.upcast_ref())
    };
    assert!(on_skip());
    ANNOUNCED.take();
    s.player.next();
    assert_eq!(s.player.current(), Some(5));
    assert!(s.ui.asking().is_some_and(|now| now.window == asking.window));
    assert!(
        says("Luz de Sábado · Lia Sampaio") && says("352,8 kHz"),
        "{:?}",
        texts()
    );
    assert!(!says("Varanda Azul") && !says("384 kHz"), "{:?}", texts());
    assert_eq!(ANNOUNCED.take(), ["Luz de Sábado · Lia Sampaio"]);
    assert!(on_skip(), "Enter still answers");
    // asked to play with the question on the screen: it is about the same song, which was said
    s.player.play();
    assert!(says("Luz de Sábado · Lia Sampaio"));
    assert_eq!(ANNOUNCED.take(), [""; 0]);

    // the answer is given, and the device turns out not to take one more: at a rate it had not been asked about
    asking.skip.emit_clicked();
    let path = path_in(&s.dir, "outra.wav");
    write_wav(&path, 50000, &[300; 50000]);
    let mut other = Track::from_path(&path);
    probe::fill(&mut other, &s.dir.path().join("cache"));
    other.title = "Outra Taxa".into();
    s.player.append(vec![other]);
    // a song that does not play is said first: the refusal does not wait for it, being of another kind
    s.ui.fila.say_skipped(u64::MAX, "Não toca: X.", "");
    ANNOUNCED.take();
    s.player.play_index(7);
    wait(&s.context, 20, "the refusal is on the screen", || {
        s.ui.fila.notice_text().contains("Outra Taxa")
    });
    let said = ANNOUNCED.take();
    assert!(said.iter().any(|words| words.contains("Outra Taxa")), "{said:?}");
}
