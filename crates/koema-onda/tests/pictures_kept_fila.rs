//! The Fila as it is right after Onda opens, with a song whose file is not there: what its row says, in the three
//! languages, and pictures of it, drawn to PNG files through GTK on a private display, no window on any real screen.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private folder, which is
//! removed at the end.

mod common;
mod names;
mod widgets;

use std::path::Path;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    i18n,
    library::{KeptFila, Library},
    look::Look,
    player::{Player, State},
    track::Track,
    ui::Ui,
};
use names::*;
use widgets::*;

fn compile_catalogues(into: &Path) {
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    for lang in ["en", "es"] {
        let dir = into.join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        let compiled = std::process::Command::new("msgfmt")
            .arg("-o")
            .arg(dir.join("koema-onda.mo"))
            .arg(po.join(format!("{lang}.po")))
            .status();
        assert!(compiled.expect("msgfmt is installed").success());
    }
}

#[test]
fn the_row_of_a_song_that_is_not_there_says_so_right_after_the_opening() {
    setup();
    let broadway = Broadway::start(112);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let locales = temp();
    compile_catalogues(locales.path());
    std::fs::create_dir_all(pictures_dir()).unwrap();
    let home = temp();
    let tracks = SONGS
        .iter()
        .take(5)
        .enumerate()
        .map(|(at, (title, artist, album, seconds))| {
            let path = path_in(&home, &format!("{at}.flac"));
            if at != 2 {
                let tags = format!("title=\\\"{title}\\\",artist=\\\"{artist}\\\",album=\\\"{album}\\\"");
                make_tone(&path, FORMATS[0], *seconds as f64, 440, &tags);
            }
            Track {
                title: title.to_string(),
                artist: artist.to_string(),
                album: album.to_string(),
                duration: Some(seconds * 1_000_000_000),
                of_library: true,
                ..Track::from_path(&path)
            }
        });
    let fila = KeptFila {
        tracks: tracks.collect(),
        current: Some(1),
        position: 42_000_000_000,
        ..KeptFila::default()
    };
    Library::open(home.path()).unwrap().keep_fila(&fila, 1).unwrap();
    for (lang, sentence) in [
        ("pt", "Não encontrada agora. Se está num disco, conecte-o."),
        ("en", "Not found now. If it is on a disk, connect it."),
        ("es", "No se encuentra ahora. Si está en un disco, conéctalo."),
    ] {
        // SAFETY: the one test of this binary; nothing else reads the environment meanwhile.
        unsafe {
            std::env::set_var("LC_ALL", "en_US.utf8");
            std::env::set_var("LANGUAGE", lang);
        }
        i18n::init(locales.path());
        for (dark, theme) in [(true, "escuro"), (false, "claro")] {
            for (scale, size) in [(1.0, 100), (1.5, 150)] {
                let name = format!("fila-ao-abrir-{theme}-{lang}-{size}");
                let mut look = Look::new(dark);
                look.text_scale = scale;
                let player = Player::new(sink().0).unwrap();
                let ui = Ui::new(&app, &player, &look);
                ui.window.set_default_size(1000, 700);
                ui.window.present();
                let keeper = ui.keep_fila(home.path());
                let rows = || -> Vec<gtk::Label> {
                    all_widgets(&ui.window)
                        .into_iter()
                        .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                        .filter(|label| label.is_mapped() && label.text() == sentence)
                        .collect()
                };
                wait(&context, 20, &name, || rows().len() == 1);
                let label = rows().remove(0);
                assert!(label.has_css_class("aviso-faixa"), "{name}");
                let hint = std::iter::successors(label.parent(), |widget| widget.parent())
                    .find_map(|widget| widget.tooltip_text())
                    .expect("the row has a hint");
                assert!(hint.starts_with(sentence), "{name}: {hint}");
                assert_eq!(player.state(), State::Paused);
                shoot(&ui.window, &context, &pictures_dir().join(format!("{name}.png")));
                assert_eq!(ui.fila.notice_text(), "", "{name}: nobody asked for that song");
                let row = fila_lines(&ui.window)[2].parent().unwrap();
                assert!(
                    has_label(
                        &row,
                        &format!("3. Ciranda do Fim da Tarde Tião do Cavaquinho. {sentence}")
                    ),
                    "{name}: the row's name"
                );
                println!("{name}: cut {}", label.layout().is_ellipsized());
                // nothing is written: each picture is of the same Fila
                drop(keeper);
                ui.window.destroy();
                pump(&context, 200);
            }
        }
    }
}
