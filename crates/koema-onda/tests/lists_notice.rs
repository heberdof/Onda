//! What an opening left out stays told while the songs are read: a private Broadway display and files written by
//! the test, no window on any real screen, no sound.

mod common;
mod widgets;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, m3u::MAX_NAMED, player::Player, ui::Ui};
use widgets::*;

#[test]
fn a_song_that_does_not_play_does_not_take_the_place_of_what_the_list_left_out() {
    setup();
    let broadway = Broadway::start(105);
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

    let dir = temp();
    write_wav(&path_in(&dir, "a.wav"), 44100, &[300; 441]);
    std::fs::write(path_in(&dir, "ruim.mp3"), "").unwrap();
    std::fs::write(path_in(&dir, "vazia.mp3"), "").unwrap();
    let list = path_in(&dir, "Tudo.m3u");
    std::fs::write(&list, format!("ruim.mp3\n{}", "a.wav\n".repeat(MAX_NAMED))).unwrap();
    ui.open_paths(&[list, path_in(&dir, "falta.wav")], false);
    wait_opened(&ui);
    let left_out = ui.fila.notice_text();
    assert!(
        left_out.starts_with("A lista Tudo.m3u não foi lida até o fim"),
        "{left_out}"
    );
    assert!(left_out.contains("1 arquivo ficou de fora"), "{left_out}");
    let fails = |title: &str| {
        wait(&context, 90, "the failure is told", || {
            ui.fila.notice_text().contains(&format!("Não toca: {title}"))
        });
        ui.fila.notice_text()
    };
    let said = fails("ruim");
    assert!(said.starts_with(&format!("{left_out}\nNão toca: ruim")), "{said}");
    // one failure at a time, as before
    ui.fila.say("Não toca: outra");
    assert_eq!(ui.fila.notice_text(), format!("{left_out}\nNão toca: outra"));

    // closed by the person, it does not come back
    let close = all_widgets(&ui.window)
        .into_iter()
        .find(|widget| {
            widget
                .tooltip_text()
                .is_some_and(|text| text == "Fechar a mensagem")
                // the Biblioteca has a notice of its own
                && !widget.parent().unwrap().has_css_class("calma")
        })
        .and_downcast::<gtk::Button>()
        .unwrap();
    close.emit_clicked();
    ui.fila.say("Não toca: outra");
    assert_eq!(ui.fila.notice_text(), "Não toca: outra");

    // a new opening says its own
    ui.open_paths(&[path_in(&dir, "vazia.mp3")], false);
    wait_opened(&ui);
    assert_eq!(ui.fila.notice_text(), "");
    let said = fails("vazia");
    assert!(said.starts_with("Não toca: vazia"), "{said}");

    // on a low screen the buttons that play stay on the window, whatever is said: 768 points less a panel
    let min = |lines: usize, line: &str| {
        ui.fila.say_left_out(&vec![line; lines].join("\n"));
        pump(&context, 300);
        ui.window.measure(gtk::Orientation::Vertical, 1000).0
    };
    let heights = [
        min(0, ""),
        min(1, "Não toca"),
        min(8, "Não toca"),
        min(1, &"um título sem fim ".repeat(500)),
    ];
    assert!(heights.iter().all(|&height| height <= 768 - 48), "{heights:?}");
    // nothing is cut there: the hint has only the technical sentence
    let hint = || {
        let mut widgets = all_widgets(&ui.window).into_iter();
        let notice = widgets.find(|widget| {
            widget.accessible_role() == gtk::AccessibleRole::Alert && !widget.has_css_class("calma")
        });
        notice.unwrap().tooltip_text().unwrap_or_default().to_string()
    };
    assert_eq!(hint(), "");
    ui.fila.say_with_detail("Não toca", "not-negotiated");
    assert_eq!(hint(), "Detalhe técnico: not-negotiated");
    // the most that is said in one opening shows whole
    min(8, "Não toca");
    assert_eq!(hint(), "");
    let text = all_widgets(&ui.window)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
        .find(|label| label.text().starts_with("Não toca\nNão toca"))
        .unwrap();
    assert_eq!(text.layout().line_count(), 8);
    assert!(!text.layout().is_ellipsized());

    // nor with the empty page beneath the message
    player.clear();
    let height = min(8, "Não toca");
    assert!(height <= 768 - 48, "{height} with nothing in the Fila");
}
