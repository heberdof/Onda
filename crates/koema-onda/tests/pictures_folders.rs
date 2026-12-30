//! Pictures of the section "Biblioteca" of the settings in both looks, in the three languages and with larger text,
//! with folders made up for it. Drawn to PNG files through GTK on a private display, no window on any real screen (see
//! `pictures_dir`).

mod common;
mod widgets;

use std::{fs, path::Path};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    indexer::{NoFolder, Report},
    library::{Kept, Song},
    look::Look,
    player::Player,
    ui::{Page, Ui},
};
use widgets::{pictures_dir, shoot};

const FOLDERS: [(&str, usize); 3] = [
    ("/home/bia/Músicas", 1),
    ("/mnt/musicas/Discos", 812),
    ("/run/media/bia/Viagem/Shows gravados", 0),
];

fn songs() -> Vec<Kept> {
    let all = FOLDERS
        .iter()
        .flat_map(|(folder, many)| (0..*many).map(move |at| format!("{folder}/{at}.flac")));
    all.enumerate()
        .map(|(at, path)| Kept {
            id: (at as i64, 0),
            added: 0,
            song: Song {
                sound: path.into(),
                title: format!("{at}"),
                ..Song::default()
            },
        })
        .collect()
}

#[test]
fn the_folders_in_both_looks_three_languages_and_two_sizes() {
    setup();
    // the system names a folder of music
    fs::write(
        barrier_root().join("config/user-dirs.dirs"),
        "XDG_MUSIC_DIR=\"$HOME/Músicas\"\n",
    )
    .unwrap();
    let broadway = Broadway::start(118);
    broadway.use_in_this_process();
    unsafe { std::env::set_var("LC_ALL", "pt_BR.utf8") };
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let out = pictures_dir();
    fs::create_dir_all(&out).unwrap();
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    let locale = temp();
    for lang in ["en", "es"] {
        let folder = locale.path().join(lang).join("LC_MESSAGES");
        fs::create_dir_all(&folder).unwrap();
        let made = std::process::Command::new("msgfmt")
            .arg("-o")
            .arg(folder.join("koema-onda.mo"))
            .arg(po.join(format!("{lang}.po")))
            .status();
        assert!(made.unwrap().success());
    }
    let all = temp();
    let home = all
        .path()
        .join("Configurações da Bia/Computador da sala de música");
    fs::create_dir_all(home.join("onda")).unwrap();
    let file = home.join("onda/config.toml");
    let list = |folders: &[&str]| fs::write(&file, format!("[library]\nfolders = {folders:?}\n")).unwrap();
    let window = |dark: bool, text_scale: f64| {
        let mut look = Look::new(dark);
        look.text_scale = text_scale;
        let ui = Ui::new(&app, &Player::new(sink().0).unwrap(), &look);
        ui.biblioteca.set_settings_home(&home);
        ui.window.set_default_size(1100, 820);
        ui.window.present();
        ui.biblioteca.show(songs());
        ui.biblioteca.tell(Report {
            refused: vec![(FOLDERS[2].0.into(), NoFolder::Missing)],
            ..Report::default()
        });
        ui.show(Page::Settings);
        pump(&context, 800);
        ui
    };
    let picture = |ui: &Ui, name: &str| {
        // the section is the last of the page, once this has its height
        pump(&context, 500);
        let place = ui.settings.root.vadjustment();
        place.set_value(place.upper());
        pump(&context, 1200);
        shoot(&ui.window, &context, &out.join(format!("pastas-{name}.png")));
    };
    for (lang, short) in [("pt_BR", "pt"), ("en", "en"), ("es", "es")] {
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        for (dark, theme) in [(true, "escuro"), (false, "claro")] {
            for (scale, size) in [(1.0, 100), (1.5, 150)] {
                list(&FOLDERS.map(|(folder, _)| folder));
                let ui = window(dark, scale);
                picture(&ui, &format!("1-tres-{theme}-{short}-{size}"));
                if dark == (scale == 1.0) {
                    ui.folders
                        .chosen(Ok(gtk::gio::File::for_path("/mnt/musicas/Discos/Rio")));
                    picture(&ui, &format!("2-ja-lida-{theme}-{short}-{size}"));
                    list(&[]);
                    ui.folders.refresh();
                    picture(&ui, &format!("3-nenhuma-{theme}-{short}-{size}"));
                    fs::write(&file, "[library]\nfolders = [\"/mnt/musicas/Discos\", 3]\n").unwrap();
                    ui.folders.refresh();
                    picture(&ui, &format!("4-lista-em-parte-{theme}-{short}-{size}"));
                    fs::write(&file, "[library]\nfolders = 3\n").unwrap();
                    ui.folders.refresh();
                    picture(&ui, &format!("5-lista-nao-entendida-{theme}-{short}-{size}"));
                }
                ui.window.destroy();
                pump(&context, 200);
            }
        }
    }
}
