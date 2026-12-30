//! Pictures of the albums of the library, for the eyes: both looks, three languages, text at 150%. On a private display.

mod common;
mod widgets;

use std::path::Path;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    library::{Kept, Song},
    look::Look,
    player::Player,
    ui::{Page, Ui},
};
use widgets::*;

/// Name, artist, how many songs, and whether it has a cover.
const ALBUMS: &[(&str, &str, u32, bool)] = &[
    ("Caderno de Chuva", "Lia Sampaio", 9, true),
    ("Maré Mansa", "Marina Calado", 11, true),
    ("Pedra e Brisa", "Orquestra Vale Verde", 7, true),
    ("Rua das Jabuticabeiras", "Tião do Cavaquinho", 12, true),
    ("Gravações do Sítio", "Marina Calado", 6, false),
    ("Sambas de Roda", "", 14, true),
    ("Varanda Azul", "Lia Sampaio", 10, true),
    (
        "Canções para uma Tarde Muito Comprida",
        "Orquestra Vale Verde",
        8,
        true,
    ),
];

fn songs(music: &Path) -> Vec<Kept> {
    let mut songs = Vec::new();
    for (at, (album, artist, count, has_cover)) in ALBUMS.iter().enumerate() {
        let folder = music.join(at.to_string());
        std::fs::create_dir_all(&folder).unwrap();
        if *has_cover {
            draw_cover(&folder.join("cover.png"), at);
        }
        for number in 1..=*count {
            let sound = folder.join(format!("{number}.flac"));
            std::fs::write(&sound, "no sound").unwrap();
            let song = Song {
                sound,
                title: format!("Faixa de exemplo {number}"),
                artist: match artist.is_empty() {
                    true => format!("Artista {number}"),
                    false => artist.to_string(),
                },
                album: album.to_string(),
                number: Some(number),
                duration: Some(u64::from(150 + number * 13) * 1_000_000_000),
                ..Song::default()
            };
            let id = ((at * 100) as i64 + i64::from(number), 0);
            songs.push(Kept {
                id,
                added: at as i64,
                song,
            });
        }
    }
    songs
}

#[test]
fn the_albums_in_both_looks_and_three_languages() {
    setup();
    let broadway = Broadway::start(176);
    broadway.use_in_this_process();
    // SAFETY: nothing else of the test runs yet
    unsafe { std::env::set_var("LC_ALL", "pt_BR.utf8") };
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let out = pictures_dir();
    std::fs::create_dir_all(&out).unwrap();
    let (music, locale) = (temp(), temp());
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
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
    for (lang, short) in [("pt_BR", "pt"), ("en", "en"), ("es", "es")] {
        // SAFETY: as the other tests of pictures do, between two windows
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        for (dark, theme) in [(true, "escuro"), (false, "claro")] {
            for (scale, size) in [(1.0, "100"), (1.5, "150")] {
                let player = Player::new(sink().0).unwrap();
                let mut look = Look::new(dark);
                look.text_scale = scale;
                let ui = Ui::new(&app, &player, &look);
                ui.window.set_default_size(1100, 820);
                ui.window.present();
                ui.show(Page::Biblioteca);
                pump(&context, 300);
                ui.biblioteca.show(songs(music.path()));
                wait(&context, 20, "the songs are shown", || {
                    !ui.biblioteca.titles().is_empty()
                });
                let grid = show_albums(&ui);
                let picture = |name: &str| {
                    pump(&context, 1200);
                    let name = format!("{name}-{theme}-{size}-{short}.png");
                    shoot(&ui.window, &context, &out.join(name));
                };
                picture("albuns");
                grid.emit_by_name::<()>("activate", &[&0u32]);
                picture("um-album");
                ui.window.destroy();
            }
        }
    }
}
