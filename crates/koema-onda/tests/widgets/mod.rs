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

/// The list of the Fila, or that of the library.
pub fn list_of(window: &gtk::ApplicationWindow, library: bool) -> gtk::ListView {
    all_widgets(window)
        .into_iter()
        .find(|widget| widget.has_css_class("faixa-lista") && widget.has_css_class("biblioteca") == library)
        .and_downcast()
        .expect("the list")
}

/// What is in the rows of a list that are made, in their order: those near the screen.
pub fn lines_in(list: &gtk::ListView) -> Vec<gtk::Widget> {
    let mut found = Vec::new();
    walk(list.upcast_ref(), &mut found);
    found.retain(|widget| widget.has_css_class("faixa"));
    found
}

/// What scrolls a list.
pub fn card_of(list: &gtk::ListView) -> gtk::ScrolledWindow {
    let card = list.ancestor(gtk::ScrolledWindow::static_type());
    card.and_downcast().expect("the list scrolls")
}

/// The rows of a list that are on the screen. The toolkit keeps some that are not, as the one the keyboard was on.
pub fn on_screen(list: &gtk::ListView) -> Vec<gtk::Widget> {
    let card = card_of(list);
    let mut lines = lines_in(list);
    lines.retain(|line| {
        let bounds = line.compute_bounds(&card).unwrap();
        line.is_mapped() && bounds.y() + bounds.height() > 0.0 && bounds.y() < card.height() as f32
    });
    lines
}

/// Waits until the window drew what was just done: rows take their places in a frame, and a private display may take
/// a second to ask for one.
pub fn drawn(window: &gtk::ApplicationWindow, context: &glib::MainContext) {
    let clock = window.frame_clock().expect("the window is shown");
    let frame = clock.frame_counter();
    window.queue_draw();
    wait(context, 20, "the window draws", || {
        clock.frame_counter() >= frame + 2
    });
}

pub fn fila_lines(window: &gtk::ApplicationWindow) -> Vec<gtk::Widget> {
    lines_in(&list_of(window, false))
}

pub fn fila_card(window: &gtk::ApplicationWindow) -> gtk::ScrolledWindow {
    card_of(&list_of(window, false))
}

/// How many rows the list of the Fila has, made or not.
pub fn fila_length(window: &gtk::ApplicationWindow) -> usize {
    let rows = list_of(window, false).model();
    rows.map_or(0, |rows| rows.n_items() as usize)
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

/// Draws the window, or something in it, as it is now to `path`.
pub fn shoot(window: &impl IsA<gtk::Widget>, context: &glib::MainContext, path: &Path) {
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

/// A cover drawn by the test: a gradient, a sun and waves, in the colours of `seed`.
pub fn draw_cover(path: &Path, seed: usize) {
    let mut surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 400, 400).unwrap();
    let cr = gtk::cairo::Context::new(&surface).unwrap();
    let palettes = [
        ((0.03, 0.12, 0.25), (0.1, 0.35, 0.65), (0.92, 0.72, 0.5)),
        ((0.45, 0.3, 0.2), (0.85, 0.6, 0.35), (0.98, 0.9, 0.7)),
        ((0.15, 0.35, 0.3), (0.3, 0.6, 0.5), (0.95, 0.85, 0.55)),
    ];
    let (a, b, sun) = palettes[seed % 3];
    let gradient = gtk::cairo::LinearGradient::new(0.0, 0.0, 400.0, 400.0);
    gradient.add_color_stop_rgb(0.0, a.0, a.1, a.2);
    gradient.add_color_stop_rgb(1.0, b.0, b.1, b.2);
    cr.set_source(&gradient).unwrap();
    cr.paint().unwrap();
    cr.set_source_rgb(sun.0, sun.1, sun.2);
    cr.arc(200.0, 160.0 + seed as f64 * 6.0, 70.0, 0.0, std::f64::consts::TAU);
    cr.fill().unwrap();
    for wave in 0..3 {
        cr.set_source_rgba(a.0, a.1, a.2, 0.55);
        let base = 250.0 + wave as f64 * 40.0;
        cr.move_to(0.0, base);
        for x in (0..=400).step_by(20) {
            cr.line_to(
                x as f64,
                base + (x as f64 / 30.0 + wave as f64 + seed as f64).sin() * 12.0,
            );
        }
        cr.line_to(400.0, 400.0);
        cr.line_to(0.0, 400.0);
        cr.fill().unwrap();
    }
    drop(cr);
    surface.flush();
    let stride = surface.stride() as usize;
    let bytes = glib::Bytes::from_owned(surface.data().unwrap().to_vec());
    gtk::gdk::MemoryTexture::new(
        400,
        400,
        gtk::gdk::MemoryFormat::B8g8r8a8Premultiplied,
        &bytes,
        stride,
    )
    .save_to_png(path)
    .unwrap();
}

/// Goes from the songs of the library to its albums, and gives their cards.
pub fn show_albums(ui: &koema_onda::ui::Ui) -> gtk::GridView {
    let all = all_widgets(&ui.window);
    // the first of the two of the choice, which comes after the menu of the order
    let mut choice = all
        .iter()
        .filter_map(|widget| widget.downcast_ref::<gtk::ToggleButton>())
        .filter(|button| button.is_mapped() && button.has_css_class("pilula"));
    let songs = choice.clone().find(|button| button.is_active());
    let albums = choice.find(|button| Some(*button) != songs && button.label().is_some());
    albums.expect("the choice").emit_clicked();
    let grid = all
        .iter()
        .find_map(|widget| widget.downcast_ref::<gtk::GridView>());
    grid.unwrap().clone()
}
