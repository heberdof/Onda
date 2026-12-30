//! Pictures of the page "Biblioteca" in both looks and in the three languages, with songs made up for it. Drawn to PNG
//! files through GTK on a private display, no window on any real screen (see `pictures_dir`).

mod common;
mod widgets;

use std::{path::Path, time::Duration};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    indexer::{Indexer, NoFolder, Report},
    library::{Kept, Problem, Song},
    look::Look,
    player::Player,
    shelf::Order,
    ui::{OPENS_WITHIN, Page, Ui},
};
use widgets::*;

/// More songs made up for the screen, beside those of the Fila.
const MORE: &[(&str, &str, &str, u64)] = &[
    ("Barco de Vidro", "Lia Sampaio", "Caderno de Chuva", 203),
    (
        "Estação das Mangueiras",
        "Tião do Cavaquinho",
        "Rua das Jabuticabeiras",
        188,
    ),
    ("Lanterna", "Orquestra Vale Verde", "Pedra e Brisa", 401),
    ("Maré Mansa", "Marina Calado", "Maré Mansa", 267),
    (
        "Noite de Quermesse",
        "Tião do Cavaquinho",
        "Rua das Jabuticabeiras",
        154,
    ),
    ("Último Bonde", "Lia Sampaio", "Caderno de Chuva", 236),
];

fn songs() -> Vec<Kept> {
    let all = SONGS.iter().chain(MORE).enumerate();
    all.map(|(at, (title, artist, album, seconds))| Kept {
        id: (at as i64, 0),
        added: at as i64,
        song: Song {
            sound: format!("/nowhere/{at:02}.flac").into(),
            title: title.to_string(),
            artist: artist.to_string(),
            album: album.to_string(),
            duration: Some(seconds * 1_000_000_000),
            away: *title == "Caderno de Chuva",
            ..Song::default()
        },
    })
    .collect()
}

#[test]
fn the_library_in_both_looks_and_three_languages() {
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
    let out = pictures_dir();
    std::fs::create_dir_all(&out).unwrap();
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
    let home = temp();
    std::fs::create_dir(home.path().join("onda")).unwrap();
    let only = "[library]\nfolders = [\"/nowhere/Música\"]\n";
    std::fs::write(home.path().join("onda/config.toml"), only).unwrap();
    for (lang, short) in [("pt_BR", "pt"), ("en", "en"), ("es", "es")] {
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        for (dark, theme) in [(true, "escuro"), (false, "claro")] {
            let window = |width: i32, text_scale: f64| {
                let player = Player::new(sink().0).unwrap();
                let mut look = Look::new(dark);
                look.text_scale = text_scale;
                let ui = Ui::new(&app, &player, &look);
                ui.biblioteca.set_settings_home(home.path());
                ui.window.set_default_size(width, 820);
                ui.window.present();
                ui.show(Page::Biblioteca);
                pump(&context, 500);
                ui
            };
            let picture = |ui: &Ui, name: &str| {
                pump(&context, 1200);
                shoot(
                    &ui.window,
                    &context,
                    &out.join(format!("biblioteca-{theme}-{short}-{name}.png")),
                );
            };
            let ui = window(1100, 1.0);
            picture(&ui, "3-procurando");
            let report = Report::default;
            ui.biblioteca.tell(report());
            picture(&ui, "2-vazia");
            for (name, report) in [
                (
                    "6-pasta-pessoal",
                    Report {
                        refused: vec![("/home/bia".into(), NoFolder::WholeHome)],
                        ..report()
                    },
                ),
                (
                    "6b-sem-a-pasta",
                    Report {
                        refused: vec![("/nowhere/Música".into(), NoFolder::Missing)],
                        ..report()
                    },
                ),
                (
                    "7-mais-novo",
                    Report {
                        problem: Some(Problem::Newer { found: 9, known: 4 }),
                        ..report()
                    },
                ),
                (
                    "8-danificada",
                    Report {
                        problem: Some(Problem::Damaged("/nowhere/a.db".into())),
                        ..report()
                    },
                ),
                (
                    "9-nao-abriu",
                    Report {
                        problem: Some(Problem::Folder(std::io::Error::other("full"))),
                        ..report()
                    },
                ),
            ] {
                ui.biblioteca.tell(report);
                picture(&ui, name);
            }
            ui.biblioteca.show(songs());
            wait(&context, 10, "the songs are shown", || {
                !ui.biblioteca.titles().is_empty()
            });
            picture(&ui, "1-com-faixas");
            ui.biblioteca.say_replaced();
            picture(&ui, "5-fila-trocada");
            if short == "pt" {
                ui.biblioteca.say_added("Lanterna");
                picture(&ui, "5b-adicionada");
            }
            // the reading stopped: alone, and beside what was done to the Fila
            ui.biblioteca.forget_what_was_said();
            let stopped = || Report {
                problem: Some(Problem::Folder(std::io::Error::other("full"))),
                ..Report::default()
            };
            ui.biblioteca.tell(stopped());
            picture(&ui, "c-parou");
            ui.biblioteca.say_replaced();
            narrow_to(&ui.window, &context, 420);
            picture(&ui, "d-parou-e-fila-trocada-estreita");
            ui.biblioteca.forget_what_was_said();
            ui.biblioteca.tell(Report::default());
            ui.window.set_default_size(1000, 700);
            pump(&context, 600);
            // the menus are drawn apart: they are windows of their own
            let menus: Vec<_> = all_widgets(&ui.window)
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::PopoverMenu>().ok())
                .collect();
            for (menu, name) in menus.iter().zip(["a-ordenar", "b-menu-da-linha"]) {
                menu.popup();
                pump(&context, 600);
                if menu.is_mapped() {
                    shoot(
                        menu,
                        &context,
                        &out.join(format!("biblioteca-{theme}-{short}-{name}.png")),
                    );
                }
                menu.popdown();
                pump(&context, 300);
            }
            ui.window.destroy();
            for (text_scale, order, name) in [
                (1.0, Order::Title, "4-estreita"),
                (1.5, Order::Added, "4b-estreita-150"),
            ] {
                let ui = window(420, text_scale);
                ui.biblioteca.show(songs());
                wait(&context, 10, "the songs are shown", || {
                    !ui.biblioteca.titles().is_empty()
                });
                ui.biblioteca.sort_by(order);
                ui.biblioteca.say_replaced();
                narrow_to(&ui.window, &context, 420);
                picture(&ui, name);
                if text_scale > 1.0 {
                    ui.biblioteca.tell(Report {
                        problem: Some(Problem::Damaged("/nowhere/a.db".into())),
                        ..Report::default()
                    });
                    picture(&ui, "e-danificada-e-fila-trocada-estreita-150");
                    ui.biblioteca.tell(Report {
                        problem: Some(Problem::Folder(std::io::Error::other("full"))),
                        ..Report::default()
                    });
                    picture(&ui, "f-parou-e-fila-trocada-estreita-150");
                    // another program has the library when it is tried again
                    {
                        OPENS_WITHIN.set(Duration::from_secs(1));
                        let held = temp();
                        let folder = held.path().join("data/onda");
                        std::fs::create_dir_all(&folder).unwrap();
                        let lock = std::fs::File::create(folder.join("library.lock")).unwrap();
                        lock.lock().unwrap();
                        let (data, home) = (held.path().join("data"), held.path().join("home"));
                        ui.biblioteca
                            .follow(None, move || Indexer::start(&data, &home, &[]));
                        pump(&context, 1500);
                        picture(&ui, "g-nao-abriu-e-fila-trocada-estreita-150");
                        ui.biblioteca.close();
                        // and the page with no song in it
                        ui.biblioteca.forget_what_was_said();
                        ui.biblioteca.show(Vec::new());
                        wait(&context, 10, "the list is empty", || {
                            ui.biblioteca.titles().is_empty()
                        });
                        ui.biblioteca.tell(Report {
                            problem: Some(Problem::Damaged("/nowhere/a.db".into())),
                            ..Report::default()
                        });
                        picture(&ui, "h-danificada-sem-faixas-estreita-150");
                    }
                }
                ui.window.destroy();
            }
        }
    }
}
