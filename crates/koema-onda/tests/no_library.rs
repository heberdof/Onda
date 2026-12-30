//! With no library to show, whatever the reason, Onda opens on the Fila, the page Biblioteca says why, and what the
//! person opens plays. Files and folders of the test's own, a private display, no sound.

mod common;
mod widgets;

use std::{fs, path::Path};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    folders,
    library::Library,
    look::Look,
    player::{Player, State},
    ui::{Page, Ui},
};

/// What is wrong, done to the folder of the data and with the file of the library that was in it; the language, and the
/// title and the text of the page in it. `{}` is the person's home; with no text here, any will do. One that ends in
/// `WITH_A_SONG` is Onda opened by a song: it opens before the library is looked at.
type Way = (
    &'static str,
    fn(&Path, &Path),
    &'static str,
    &'static str,
    &'static str,
);

const WITH_A_SONG: &str = ", opened by a song";

const NEWER: fn(&Path, &Path) = |_, file| {
    let db = rusqlite::Connection::open(file).unwrap();
    db.pragma_update(None, "user_version", 9999).unwrap();
};

const DAMAGED: fn(&Path, &Path) = |_, file| fs::write(file, [b'x'; 8192]).unwrap();

const WAYS: [Way; 9] = [
    ("empty", |_, _| {}, "pt_BR", "Sua biblioteca está vazia", ""),
    (
        "put aside",
        DAMAGED,
        "pt_BR",
        "A biblioteca estava danificada",
        "",
    ),
    (
        "put aside, opened by a song",
        DAMAGED,
        "pt_BR",
        "A biblioteca estava danificada",
        "",
    ),
    (
        "did not open",
        |data, _| {
            fs::remove_dir_all(data).unwrap();
            fs::write(data, "a file where the folder goes").unwrap();
        },
        "pt_BR",
        "A biblioteca não abriu",
        "",
    ),
    (
        "the whole home",
        |_, _| {},
        "pt_BR",
        "O Onda não leu “{}”",
        "O sistema diz que a sua pasta de músicas é a sua pasta pessoal inteira, e o Onda não lê tudo o que é seu. Abra suas músicas pelos botões abaixo.",
    ),
    (
        "of a newer Onda",
        NEWER,
        "pt_BR",
        "A biblioteca é de um Onda mais novo",
        "Para usá-la, atualize o Onda. Nada nela foi mudado, e abrir arquivos continua funcionando.",
    ),
    (
        "of a newer Onda, opened by a song",
        NEWER,
        "pt_BR",
        "A biblioteca é de um Onda mais novo",
        "",
    ),
    (
        "of a newer Onda, in English",
        NEWER,
        "en",
        "The library is from a newer Onda",
        "To use it, update Onda. Nothing in it was changed, and opening files still works.",
    ),
    (
        "of a newer Onda, in Spanish",
        NEWER,
        "es",
        "La biblioteca es de un Onda más nuevo",
        "Para usarla, actualiza Onda. No se ha cambiado nada en ella, y abrir archivos sigue funcionando.",
    ),
];

/// The catalogues, compiled the way the package will.
fn compile_catalogues(into: &Path) {
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    for lang in ["en", "es"] {
        let dir = into.join(lang).join("LC_MESSAGES");
        fs::create_dir_all(&dir).unwrap();
        let mut made = std::process::Command::new("msgfmt");
        made.arg("-o").arg(dir.join("koema-onda.mo"));
        made.arg(po.join(format!("{lang}.po")));
        assert!(made.status().unwrap().success());
    }
}

// GTK has one display for the whole process: one test goes through all the ways
#[test]
fn with_no_library_onda_opens_and_plays_whatever_the_reason() {
    setup();
    // SAFETY: before GTK starts, and any thread with it
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    let broadway = Broadway::start(179);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    // the system says that the folder of the songs is the whole home: only for who has no list written
    fs::write(
        barrier_root().join("config/user-dirs.dirs"),
        "XDG_MUSIC_DIR=\"$HOME/\"\n",
    )
    .unwrap();
    assert_eq!(folders::of_the_system(), [glib::home_dir()]);
    let locale = temp();
    compile_catalogues(locale.path());
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let mut wrong = Vec::new();
    for (way, spoil, lang, title, text) in WAYS {
        // SAFETY: as the other tests of the languages do; nothing reads the language meanwhile
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        let dir = temp();
        let whole = way == "the whole home";
        let [home, data, settings] = ["home", "data", "config"].map(|name| path_in(&dir, name));
        let home = if whole { glib::home_dir() } else { home };
        let music = home.join("Música");
        for folder in [&music, &data, &settings.join("onda")] {
            fs::create_dir_all(folder).unwrap();
        }
        drop(Library::open(&data).unwrap());
        spoil(&data, &data.join("onda/library.db"));
        let read = if whole { &home } else { &music };
        if whole {
            // one that would be in the library if the home were read
            make_tone(&home.join("em-casa.flac"), FORMATS[0], 1.0, 440, "");
        } else {
            let list = format!("[library]\nfolders = [{:?}]\n", read.to_str().unwrap());
            fs::write(settings.join("onda/config.toml"), list).unwrap();
        }
        let song = path_in(&dir, "aberta.flac");
        make_tone(&song, FORMATS[0], 20.0, 440, "");

        let (sink, capture) = sink();
        let player = Player::new(sink).unwrap();
        let ui = Ui::new(&app, &player, &Look::new(true));
        ui.biblioteca.set_settings_home(&settings);
        let (at, person, config) = (data.clone(), home.clone(), settings.clone());
        ui.biblioteca
            .follow(Some(read.clone()), move || folders::follow(&at, &person, &config));
        let title = title.replace("{}", home.to_str().unwrap());
        let open = || {
            capture.clear();
            ui.open_paths(std::slice::from_ref(&song), true);
        };
        let at_once = way.ends_with(WITH_A_SONG);
        if at_once {
            open();
            let said = ui.biblioteca.empty_says();
            assert!(said.is_none_or(|(first, _)| first != title), "{way}: too late");
        }
        ui.window.present();

        let opens = ui.current_page() == Page::Fila;
        // the person goes there
        ui.show(Page::Biblioteca);
        let mut said = None;
        let as_it_is = |said: &Option<(String, String)>| {
            said.as_ref()
                .is_some_and(|(first, rest)| *first == title && (text.is_empty() || rest == text))
        };
        for _ in 0..200 {
            pump(&context, 50);
            // what is written on the screen, and not only what the page would say
            said = ui.biblioteca.empty_says().filter(|(first, rest)| {
                let labels = widgets::all_widgets(&ui.window);
                let labels = labels
                    .iter()
                    .filter_map(|widget| widget.downcast_ref::<gtk::Label>());
                let seen: Vec<_> = labels
                    .filter(|label| label.is_mapped())
                    .map(|label| label.text())
                    .collect();
                [first, rest]
                    .iter()
                    .all(|text| text.is_empty() || seen.iter().any(|label| label == *text))
            });
            if as_it_is(&said) {
                break;
            }
        }
        if !opens || !as_it_is(&said) {
            wrong.push(format!(
                "{way}: it opens on the Fila: {opens}; the page says {said:?}"
            ));
        }
        if !at_once {
            open();
        }
        // played, and not silence: frames alone would also count what was only made ready, and zeros
        let sound = || {
            let played = capture.chunks().into_iter().filter(|chunk| !chunk.held);
            played
                .flat_map(|chunk| chunk.left)
                .filter(|sample| *sample != 0)
                .count()
        };
        for _ in 0..200 {
            pump(&context, 50);
            if sound() > 0 && player.state() == State::Playing {
                break;
            }
        }
        let (tracks, state, heard) = (player.tracks(), player.state(), sound());
        if tracks.len() != 1 || state != State::Playing || heard == 0 {
            wrong.push(format!(
                "{way}: {} in the Fila, {state:?}, {heard} samples heard",
                tracks.len()
            ));
        }
        println!("{way}: {said:?}, {state:?}, {heard} samples");
        ui.biblioteca.close();
        ui.window.destroy();
        pump(&context, 200);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
