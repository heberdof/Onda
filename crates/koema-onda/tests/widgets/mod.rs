//! What the window tests share beyond `common`: walking the widgets, drawing the window to a picture,
//! a Fila made up for the screen.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{player::Player, track::Track};

use crate::common::{barrier_root, pump, sink, wait};

pub fn walk(widget: &gtk::Widget, found: &mut Vec<gtk::Widget>) {
    found.push(widget.clone());
    let mut child = widget.first_child();
    while let Some(c) = child {
        walk(&c, found);
        child = c.next_sibling();
    }
}

pub fn all_widgets(window: &gtk::ApplicationWindow) -> Vec<gtk::Widget> {
    let mut all = Vec::new();
    walk(window.upcast_ref(), &mut all);
    all
}

pub fn texts_of(window: &gtk::ApplicationWindow) -> Vec<String> {
    all_widgets(window)
        .iter()
        .filter_map(|w| w.downcast_ref::<gtk::Label>().map(|l| l.text().to_string()))
        .collect()
}

pub fn pictures_dir() -> PathBuf {
    match std::env::var_os("ONDA_PICTURES_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => barrier_root().join("pictures"),
    }
}

/// Draws the window as it is now to `path`.
pub fn shoot(window: &gtk::ApplicationWindow, context: &glib::MainContext, path: &Path) {
    pump(context, 700);
    wait(context, 10, "the window has a size", || {
        window.width() > 0 && window.height() > 0
    });
    let paintable = gtk::WidgetPaintable::new(Some(window));
    // the first frame of a window may not be drawn yet: ask again a few times
    let mut node = None;
    for _ in 0..10 {
        let (w, h) = (window.width(), window.height());
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(snapshot.upcast_ref::<gtk::gdk::Snapshot>(), w as f64, h as f64);
        node = snapshot.to_node();
        if node.is_some() {
            break;
        }
        pump(context, 300);
    }
    let node = node.expect("the window drew something");
    let renderer = gtk::gsk::CairoRenderer::new();
    renderer.realize(None::<&gtk::gdk::Surface>).unwrap();
    let texture = renderer.render_texture(&node, None);
    texture.save_to_png(path).unwrap();
    renderer.unrealize();
    eprintln!("picture: {}", path.file_name().unwrap().to_string_lossy());
}

/// Titles and artists made up for the screen (the one real title allowed is «Águas de Março»).
pub const SONGS: &[(&str, &str, &str, u64)] = &[
    ("Farol de Papel", "Marina Calado", "Maré Mansa", 245),
    ("Janela para o Mar", "Marina Calado", "Maré Mansa", 198),
    (
        "Ciranda do Fim da Tarde",
        "Tião do Cavaquinho",
        "Rua das Jabuticabeiras",
        176,
    ),
    ("Águas de Março", "Elis Regina", "", 211),
    ("Pedra e Brisa", "Orquestra Vale Verde", "Pedra e Brisa", 342),
    ("Caderno de Chuva", "Lia Sampaio", "Caderno de Chuva", 224),
];

/// A player whose Fila holds `count` of the songs above (no file behind them: nothing plays unless the
/// test asks).
pub fn player_with_songs(count: usize) -> Player {
    let (sink, _) = sink();
    let player = Player::new(sink).unwrap();
    let tracks = SONGS
        .iter()
        .take(count)
        .enumerate()
        .map(|(at, (title, artist, album, seconds))| {
            let mut track = Track::from_path(&PathBuf::from(format!("/music/{at:02}.flac")));
            track.title = title.to_string();
            track.artist = artist.to_string();
            track.album = album.to_string();
            track.duration = Some(seconds * 1_000_000_000);
            track.format = "FLAC".into();
            track
        })
        .collect();
    player.append(tracks);
    player
}
