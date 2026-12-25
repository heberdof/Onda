//! The hint of a row that does not play, with the pointer resting on it as a person's does.

mod common;
#[path = "common/pointer.rs"]
mod pointer;

use std::time::{Duration, Instant};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, player::Player, ui::Ui};

fn all(widget: &gtk::Widget, found: &mut Vec<gtk::Widget>) {
    found.push(widget.clone());
    let mut child = widget.first_child();
    while let Some(widget) = child {
        all(&widget, found);
        child = widget.next_sibling();
    }
}

fn widgets(ui: &Ui) -> Vec<gtk::Widget> {
    let mut found = Vec::new();
    all(ui.window.upcast_ref(), &mut found);
    found
}

/// What the hint on the screen says, if there is one.
fn hint(ui: &Ui) -> Option<String> {
    let window = widgets(ui)
        .into_iter()
        .find(|widget| widget.type_().name() == "GtkTooltipWindow" && widget.is_mapped())?;
    let mut inside = Vec::new();
    all(&window, &mut inside);
    let mut labels = inside
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Label>().ok());
    labels
        .find(|label| label.is_mapped())
        .map(|label| label.text().into())
}

#[test]
fn the_pointer_resting_on_a_row_that_does_not_play_brings_the_whole_reason() {
    setup();
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    let broadway = Broadway::start(103);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let pointer = pointer::Pointer::new(&broadway);
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let dir = temp();
    let song = path_in(&dir, "Pedra.wav");
    write_wav(&song, 44_100, &[900; 88_200]);
    let stream = path_in(&dir, "Rádio.mp3");
    std::fs::write(
        &stream,
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\nhttps://radio.example.com/a.ts\n",
    )
    .unwrap();
    pointer.resize(1920, 1080);
    pump(&context, 300);
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1270, 800);
    ui.window.present();
    ui.open_paths(&[song, stream], false);
    wait(&context, 30, "the reason is known", || {
        player.tracks().len() == 2 && player.tracks()[1].failure.is_some()
    });
    pump(&context, 1500);
    let rows: Vec<_> = widgets(&ui)
        .into_iter()
        .filter(|widget| widget.is_mapped() && widget.has_css_class("faixa"))
        .filter_map(|line| line.parent())
        .collect();
    let [plays, does_not] = &rows[..] else {
        panic!("two rows are shown: {rows:?}");
    };
    let (width, height) = (does_not.width() as f32, does_not.height() as f32);
    let expected = format!(
        "Não toca: este arquivo aponta para um endereço da internet, e o Onda só toca o que está neste \
         computador\nDetalhe técnico: {}",
        player.tracks()[1].problem.as_ref().unwrap()
    );
    let mut silent = Vec::new();
    for (place, x, y) in [
        ("the number", 30.0, height / 2.0),
        ("the cover", 75.0, height / 2.0),
        ("the title", 130.0, height / 2.0 - 8.0),
        ("the reason", 130.0, height / 2.0 + 8.0),
        ("above the texts", 300.0, 6.0),
        ("below the texts", 300.0, height - 6.0),
        ("the end of the row", width - 30.0, height / 2.0),
    ] {
        // a row that plays has nothing to add, and takes away the hint of the place before
        pointer.go(plays, x, plays.height() as f32 / 2.0);
        wait(&context, 10, "the hint goes away", || hint(&ui).is_none());
        pump(&context, 1000);
        assert_eq!(hint(&ui), None, "on the row that plays");
        pointer.go(does_not, x, y);
        let end = Instant::now() + Duration::from_secs(4);
        while hint(&ui).is_none() && Instant::now() < end {
            pump(&context, 50);
        }
        match hint(&ui) {
            Some(said) => assert_eq!(said, expected, "{place}"),
            None => silent.push(place),
        }
    }
    assert!(silent.is_empty(), "no hint with the pointer on {silent:?}");
    ui.window.destroy();
}
