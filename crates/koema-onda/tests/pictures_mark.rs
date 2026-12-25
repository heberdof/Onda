//! The Fila when nothing plays, and in a pause, drawn to PNG files through GTK on a private display of
//! GTK's own: stopped by hand, after the last track, and after the device was refused. No window opens on
//! any real screen, no sound plays.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private folder.

mod common;

use std::path::{Path, PathBuf};

use common::{
    holding::Holding,
    server::{Answer, Fake},
    *,
};
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    config::Settings,
    look::Look,
    player::{Player, State},
    probe,
    track::Track,
    ui::Ui,
};

const SONGS: &[(&str, &str, u64)] = &[
    ("Farol de Papel", "Marina Calado", 245),
    ("Águas de Março", "Elis Regina", 211),
    ("Pedra e Brisa", "Orquestra Vale Verde", 342),
    ("Caderno de Chuva", "Lia Sampaio", 224),
];

/// The songs, each a real file of `seconds` that the player can play, under names and times made up.
fn songs(dir: &Path, seconds: &[usize]) -> Vec<Track> {
    SONGS
        .iter()
        .zip(seconds)
        .enumerate()
        .map(|(at, ((title, artist, shown), seconds))| {
            let path = dir.join(format!("{at}.wav"));
            write_wav(&path, 44100, &vec![500; 44100 * seconds]);
            let mut track = Track::from_path(&path);
            probe::fill(&mut track, &dir.join("cache"));
            track.title = title.to_string();
            track.artist = artist.to_string();
            track.duration = Some(shown * 1_000_000_000);
            track
        })
        .collect()
}

fn shoot(window: &gtk::ApplicationWindow, context: &glib::MainContext, path: &Path) {
    pump(context, 700);
    let paintable = gtk::WidgetPaintable::new(Some(window));
    // the first frame of a window may not be drawn yet
    let mut node = None;
    wait(context, 10, "the window drew something", || {
        let snapshot = gtk::Snapshot::new();
        let (w, h) = (window.width() as f64, window.height() as f64);
        paintable.snapshot(snapshot.upcast_ref::<gtk::gdk::Snapshot>(), w, h);
        node = snapshot.to_node();
        node.is_some()
    });
    let renderer = gtk::gsk::CairoRenderer::new();
    renderer.realize(None::<&gtk::gdk::Surface>).unwrap();
    renderer
        .render_texture(node.unwrap(), None)
        .save_to_png(path)
        .unwrap();
    renderer.unrealize();
}

#[test]
fn the_fila_is_drawn_when_nothing_plays_and_in_a_pause() {
    setup();
    let broadway = Broadway::start(97);
    broadway.use_in_this_process();
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    gtk::init().expect("GTK starts on the private display");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let bus = Bus::start("mark");
    let _server = Fake::start(&bus, 4097, Answer::No);
    let out =
        std::env::var_os("ONDA_PICTURES_DIR").map_or_else(|| barrier_root().join("pictures"), PathBuf::from);
    std::fs::create_dir_all(&out).unwrap();
    let dir = temp();

    for (dark, theme) in [(true, "escuro"), (false, "claro")] {
        for state in ["parada-a-mao", "parada-no-fim", "parada-por-falha", "em-pausa"] {
            let (sink, _) = sink();
            let player = Player::new(sink).unwrap();
            let last = if state == "parada-no-fim" { 1 } else { 60 };
            player.append(songs(dir.path(), &[60, 60, 60, last]));
            let ui = Ui::new(&app, &player, &Look::new(dark));
            ui.window.set_default_size(1000, 760);
            ui.window.present();
            let until = |what: State| wait(&context, 20, state, || player.state() == what);
            match state {
                "parada-no-fim" => {
                    player.play_index(3);
                    until(State::Playing);
                    until(State::Stopped);
                }
                "parada-por-falha" => {
                    player.set_output_factory(|_| Box::new(Holding::default()));
                    let device = Some("hw:4097".to_owned());
                    player.configure_exclusive(Settings { device, dop: false }, Some(bus.connect()));
                    player.set_exclusive(true);
                    player.confirm_exclusive();
                    player.play_index(1);
                    wait(&context, 20, "the person is told", || {
                        ui.fila.notice_text().contains("em uso por outro programa")
                    });
                    until(State::Stopped);
                }
                _ => {
                    player.play_index(1);
                    until(State::Playing);
                    pump(&context, 300);
                    if state == "em-pausa" {
                        player.pause();
                        until(State::Paused);
                    } else {
                        player.stop();
                    }
                }
            }
            shoot(&ui.window, &context, &out.join(format!("{state}-{theme}.png")));
            player.stop();
            ui.window.destroy();
            pump(&context, 200);
        }
    }
}
