//! "Reproduzindo agora" with the words of the song, drawn to PNG files through GTK on its private display: a song with
//! words, one with words that have no times, one without, a narrow window and the larger text, in the three languages
//! and in both themes. No window opens on any real screen.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private folder, which is
//! removed at the end.

mod common;
mod widgets;

use std::path::Path;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::{Player, State},
    ui::{Page, Ui},
};
use widgets::{draw_cover, pictures_dir, shoot};

/// Words made up for the picture.
const WORDS: &str = "[00:58]Dobrei o mar numa folha de caderno
[01:04]e pus na janela para secar o vento,
[01:10]o farol de papel acendeu devagar,
[01:16]sem pilha, sem fio, só de esperar.
[01:20]
[01:22]Quem passa na rua olha para cima,
[01:28]uma gaivota de linha desce e pousa,
[01:34]e a noite, que andava sem rumo,
[01:40]aprende o caminho de volta a casa.
[01:46]
[01:50]Se o barco de tinta naufragar na chuva,
[01:56]eu dobro outro mar e começo de novo.
";

/// Each line with its translation, both at the same time.
const TRANSLATED: &str = "[01:10]Dobrei o mar numa folha de caderno
[01:10]I folded the sea in a notebook page
[01:16]e pus na janela para secar o vento,
[01:16]and set it on the sill to dry the wind,
[01:22]o farol de papel acendeu devagar,
[01:22]the paper lighthouse slowly lit,
[01:28]sem pilha, sem fio, só de esperar.
[01:28]no wire, no battery, just by waiting.
";

fn compile_catalogues(into: &Path) {
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    for lang in ["en", "es"] {
        let dir = into.join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            std::process::Command::new("msgfmt")
                .args(["-o"])
                .arg(dir.join("koema-onda.mo"))
                .arg(po.join(format!("{lang}.po")))
                .status()
                .expect("msgfmt is installed")
                .success()
        );
    }
}

fn set_language(locale_dir: &Path, lang: &str) {
    // SAFETY: the one test of this binary; nothing else reads the environment meanwhile.
    unsafe {
        std::env::set_var("LC_ALL", "en_US.utf8");
        std::env::set_var("LANGUAGE", lang);
    }
    koema_onda::i18n::init(locale_dir);
}

#[test]
fn the_words_of_the_song_are_drawn() {
    setup();
    let broadway = Broadway::start(112);
    broadway.use_in_this_process();
    // SAFETY: the one test of this binary, before GTK starts.
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
        std::env::set_var("GSETTINGS_BACKEND", "memory");
    }
    gtk::init().expect("GTK starts on the private display");
    let nothing = std::env::temp_dir().join("onda-no-catalogues");
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let out = pictures_dir();
    std::fs::create_dir_all(&out).unwrap();
    let work = temp();
    let locales = temp();
    compile_catalogues(locales.path());
    let without_times: String = WORDS.lines().map(|line| format!("{}\n", &line[7..])).collect();
    let songs = [
        ("Farol de Papel", "Marina Calado", "Maré Mansa", Some(WORDS)),
        (
            "Janela para o Mar",
            "Marina Calado",
            "Maré Mansa",
            Some(&without_times[..]),
        ),
        ("Águas de Março", "Elis Regina", "", None),
        ("Dois Faróis", "Marina Calado", "Maré Mansa", Some(TRANSLATED)),
    ];
    let paths = songs.map(|(title, _, _, words)| {
        let path = work.path().join(format!("{title}.wav"));
        write_wav(&path, 8000, &vec![0; 8000 * 245]);
        if let Some(words) = words {
            std::fs::write(path.with_extension("lrc"), words).unwrap();
        }
        path
    });

    for (dark, look_name) in [(true, "escuro"), (false, "claro")] {
        for (lang, folder) in [
            ("pt_BR", &nothing),
            ("en", &locales.path().into()),
            ("es", &locales.path().into()),
        ] {
            set_language(folder, lang);
            let mut look = Look::new(dark);
            let player = Player::new(sink().0).unwrap();
            let ui = Ui::new(&app, &player, &look);
            ui.bar.freeze();
            ui.window.set_default_size(1280, 800);
            ui.window.present();
            ui.open_paths(&paths, false);
            wait_opened(&ui);
            wait(&context, 20, "the songs are read", || {
                player.tracks().iter().all(|track| track.duration.is_some())
            });
            for (at, (track, (_, artist, album, _))) in player.tracks().into_iter().zip(songs).enumerate() {
                let cover = work.path().join(format!("{at}.png"));
                draw_cover(&cover, at);
                player.update(track.id, |track| {
                    track.artist = artist.into();
                    track.album = album.into();
                    track.cover = Some(cover);
                });
            }
            ui.show(Page::Agora);
            let short = &lang[..2];
            let draw = |at: usize, what: &str| {
                player.play_index(at);
                wait(&context, 5, "it plays", || player.state() == State::Playing);
                player.pause();
                wait(&context, 5, "it pauses", || player.state() == State::Paused);
                // it takes no place before its first sound is ready
                wait(&context, 10, "the place", || {
                    player.seek(83_000_000_000);
                    pump(&context, 100);
                    player.position() >= Some(82_900_000_000)
                });
                ui.bar.show_state(State::Playing);
                ui.bar.show_position(Some(83_000_000_000), Some(245_000_000_000));
                pump(&context, 3500);
                shoot(
                    &ui.window,
                    &context,
                    &out.join(format!("onda-letra-{look_name}-{short}-{what}.png")),
                );
            };
            draw(0, "1-com-letra");
            draw(2, "2-sem-letra");
            if lang == "pt_BR" {
                draw(1, "4-letra-sem-tempos");
                draw(3, "6-verso-e-traducao");
                look.text_scale = 1.5;
                ui.apply_look(&look);
                draw(0, "5-texto-maior");
                look.text_scale = 1.0;
                ui.apply_look(&look);
            }
            narrow_to(&ui.window, &context, 600);
            draw(0, "3-janela-estreita");
            player.stop();
            ui.window.destroy();
            pump(&context, 300);
        }
    }
}
