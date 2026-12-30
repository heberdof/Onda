//! What the Fila says of a song whose file was cut short, and that it plays all the same.

mod common;
mod widgets;

use std::{cell::RefCell, rc::Rc};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::{Event, Player, State},
    ui::Ui,
};

const SAID: &str = "O arquivo está danificado ou incompleto.";

/// The words of each row of the Fila, with the classes of each.
fn rows(ui: &Ui) -> Vec<Vec<(String, Vec<String>)>> {
    let words = |line: gtk::Widget| {
        let mut inside = Vec::new();
        widgets::walk(&line, &mut inside);
        let labels = inside
            .into_iter()
            .filter_map(|one| one.downcast::<gtk::Label>().ok());
        let words = |label: gtk::Label| {
            let classes = label
                .css_classes()
                .iter()
                .map(|class| class.to_string())
                .collect();
            (label.text().to_string(), classes)
        };
        labels.map(words).collect()
    };
    widgets::fila_lines(&ui.window).into_iter().map(words).collect()
}

fn said_of(row: &[(String, Vec<String>)]) -> bool {
    row.iter()
        .any(|(words, classes)| words == SAID && classes.iter().any(|class| class == "aviso-faixa"))
}

#[test]
fn a_cut_song_says_so_on_its_line_as_soon_as_it_is_read_and_plays_what_it_has() {
    setup();
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    let broadway = Broadway::start(186);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let dir = temp();
    let made = |name: &str, format: Format, cut: bool| {
        let path = path_in(&dir, name);
        make_tone(&path, format, 4.0, 440, "artist=Ana");
        if cut {
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_len(file.metadata().unwrap().len() / 2).unwrap();
        }
        path
    };
    let songs = [
        made("whole.flac", FORMATS[0], false),
        made("cut.flac", FORMATS[0], true),
        made("cut.wav", FORMATS[1], true),
        made("last.wav", FORMATS[1], false),
    ];
    let (audio, heard) = sink();
    let player = Player::new(audio).unwrap();
    let events = Rc::new(RefCell::new(Vec::new()));
    let kept = events.clone();
    player.connect(move |event| kept.borrow_mut().push(event.clone()));
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    ui.open_paths(&songs, false);
    wait_opened(&ui);
    let marked = || rows(&ui).iter().map(|row| said_of(row)).collect::<Vec<_>>();
    wait(&context, 10, "the cut songs say so", || {
        marked() == [false, true, true, false]
    });
    assert_eq!(
        (player.state(), heard.frames()),
        (State::Stopped, 0),
        "said before they play"
    );
    let lines = widgets::fila_lines(&ui.window);
    assert_eq!(lines[1].tooltip_text().as_deref(), Some(SAID));
    assert!(!lines[1].has_css_class("faixa-recusada"), "it plays");
    assert!(rows(&ui)[0].iter().any(|(words, _)| words == "Ana"));

    player.play_index(0);
    wait(&context, 40, "the Fila ends", || {
        player.current() == Some(0) && player.state() == State::Stopped
    });
    let events = events.borrow();
    let went: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::Current(at) => *at,
            _ => None,
        })
        .collect();
    let mut order = went.clone();
    order.dedup();
    assert_eq!(order, [0, 1, 2, 3, 0]);
    assert!(!events.iter().any(|event| matches!(event, Event::Failed(..))));
    let seconds = heard.frames() as f64 / 44100.0;
    assert!(
        (11.5..12.3).contains(&seconds),
        "{seconds} s: both halves were heard"
    );
    assert_eq!(marked(), [false, true, true, false], "and it stays said");
}
