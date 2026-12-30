//! With larger text the covers of the cards grow as much, and fewer of them are side by side; and back. The cover on
//! the page of an album stays as it is.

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

/// One song of each album; every third album has no cover.
fn songs(music: &Path, albums: i64) -> Vec<Kept> {
    let song = |at: i64| {
        let folder = music.join(at.to_string());
        std::fs::create_dir(&folder).unwrap();
        if at % 3 != 2 {
            draw_cover(&folder.join("cover.png"), at as usize);
        }
        let sound = folder.join("1.flac");
        std::fs::write(&sound, "no sound").unwrap();
        let song = Song {
            sound,
            title: "Uma faixa".into(),
            album: format!("Disco {at}"),
            ..Song::default()
        };
        let (id, added) = ((at, 0), at);
        Kept { id, added, song }
    };
    (0..albums).map(song).collect()
}

/// The covers on the screen, in the order of their albums.
fn covers(ui: &Ui) -> Vec<gtk::Image> {
    let mut found: Vec<_> = all_widgets(&ui.window)
        .into_iter()
        .filter(|widget| widget.is_mapped() && widget.has_css_class("capa-album"))
        .filter_map(|widget| widget.downcast::<gtk::Image>().ok())
        .collect();
    let place = |image: &gtk::Image| {
        let at = image.compute_bounds(&ui.window).unwrap();
        (at.y() as i32, at.x() as i32)
    };
    found.sort_by_key(place);
    found
}

#[test]
fn the_covers_of_the_cards_grow_with_the_text_and_the_one_of_an_album_does_not() {
    setup();
    let broadway = Broadway::start(184);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let ui = Ui::new(&app, &Player::new(sink().0).unwrap(), &Look::new(true));
    ui.window.set_default_size(1100, 820);
    ui.window.present();
    ui.show(Page::Biblioteca);
    let music = temp();
    ui.biblioteca.show(songs(music.path(), 24));
    wait(&context, 20, "the songs are shown", || {
        ui.biblioteca.titles().len() == 24
    });
    let grid = show_albums(&ui);
    let at = |scale: f64| {
        let mut look = Look::new(true);
        look.text_scale = scale;
        ui.apply_look(&look);
    };
    // how wide the first cover is, and how many are in its row
    let seen = || {
        let shown = covers(&ui);
        let top = |image: &gtk::Image| image.compute_bounds(&ui.window).unwrap().y() as i32;
        let first = shown.first()?;
        let row = shown.iter().filter(|cover| top(cover) == top(first)).count();
        Some((first.width(), row))
    };
    let becomes = |expected: (i32, usize), what: &str| {
        wait(&context, 10, &format!("{expected:?}: {what}"), || {
            seen() == Some(expected)
        });
    };
    for (scale, expected) in [
        (1.0, (148, 4)),
        (1.25, (185, 3)),
        (1.5, (222, 3)),
        (1.0, (148, 4)),
        (1.5, (222, 3)),
    ] {
        at(scale);
        becomes(expected, &format!("the cards, text at {scale}"));
    }
    // the one on the page of an album does not, whether the text grows before or after the album is opened
    grid.emit_by_name::<()>("activate", &[&0u32]);
    becomes((148, 1), "the album, text at 1.5");
    for scale in [1.0, 1.5] {
        at(scale);
        pump(&context, 1000);
        becomes((148, 1), &format!("the album, text at {scale}"));
    }
}
