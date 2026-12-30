//! Pictures of what the window says of a list of songs that was opened: what was left out, in both looks, in
//! the three languages. Drawn to PNG files through GTK on a private display, no window on any real screen (see
//! `pictures_dir`).

mod common;
mod widgets;

use std::path::Path;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, m3u::MAX_NAMED, player::Player, ui::Ui};
use widgets::*;

#[test]
fn what_is_left_out_of_a_list_in_both_looks_and_three_languages() {
    setup();
    let broadway = Broadway::start(98);
    broadway.use_in_this_process();
    unsafe { std::env::set_var("LC_ALL", "pt_BR.utf8") };
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    std::fs::create_dir_all(pictures_dir()).unwrap();

    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    let locale = temp();
    for lang in ["en", "es"] {
        let folder = locale.path().join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&folder).unwrap();
        let made = std::process::Command::new("msgfmt")
            .arg("-o")
            .arg(folder.join("koema-onda.mo"))
            .arg(po.join(format!("{lang}.po")))
            .status();
        assert!(made.unwrap().success());
    }

    let dir = temp();
    for song in ["Caderno de Chuva", "Pedra e Brisa"] {
        write_wav(&path_in(&dir, &format!("{song}.wav")), 44100, &[500; 44100]);
    }
    // damaged: it is told below what the list left out
    std::fs::write(path_in(&dir, "Farol.mp3"), "").unwrap();
    let songs = "Caderno de Chuva.wav\nPedra e Brisa.wav\n";
    let list = |name: &str, text: String| {
        let path = path_in(&dir, name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let lists = [
        (
            "ficou-de-fora",
            list(
                "Festa.m3u",
                format!("{songs}Janela.mp3\nhttp://radio.exemplo/ao-vivo\n"),
            ),
        ),
        ("sem-musica", list("Vazia.m3u", "#EXTM3U\n".into())),
        (
            "grande-demais",
            list("Tudo.m3u", format!("Farol.mp3\n{}", songs.repeat(MAX_NAMED))),
        ),
    ];
    for (lang, words) in [
        (
            "pt_BR",
            ["2 arquivos ficaram", "não tem nenhuma", "não foi lida até o fim"],
        ),
        (
            "en",
            ["2 files were", "it has no songs", "was not read to its end"],
        ),
        (
            "es",
            [
                "2 archivos quedaron",
                "no tiene ninguna",
                "no se leyó hasta el final",
            ],
        ),
    ] {
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        for (dark, theme) in [(true, "escuro"), (false, "claro")] {
            for ((name, list), words) in lists.iter().zip(words) {
                let player = Player::new(sink().0).unwrap();
                let ui = Ui::new(&app, &player, &Look::new(dark));
                ui.window.set_default_size(1000, 820);
                ui.window.present();
                pump(&context, 500);
                ui.open_paths(std::slice::from_ref(list), false);
                wait_opened(&ui);
                wait(&context, 90, "the files are read", || {
                    ui.player.tracks().iter().all(|track| track.read)
                });
                wait(&context, 90, "the damaged song is told", || {
                    *name != "grande-demais" || ui.fila.notice_text().contains("Farol")
                });
                pump(&context, 800);
                let said = ui.fila.notice_text();
                assert!(said.contains(words), "{lang}: {said}");
                let file = format!("lista-{name}-{theme}-{lang}.png");
                shoot(&ui.window, &context, &pictures_dir().join(file));
                ui.window.destroy();
                pump(&context, 200);
            }
        }
    }
}
