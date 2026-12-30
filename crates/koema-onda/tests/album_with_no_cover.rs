//! An album with no cover has a quiet frame with a small note in it, as big as a cover: on its card and on its page.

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
fn an_album_with_no_cover_has_a_quiet_frame_with_a_small_note() {
    setup();
    let broadway = Broadway::start(183);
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
    ui.biblioteca.show(songs(music.path(), 3));
    wait(&context, 20, "the songs are shown", || {
        ui.biblioteca.titles().len() == 3
    });
    let grid = show_albums(&ui);
    wait(&context, 20, "the two covers come", || {
        let shown = covers(&ui);
        shown.iter().filter(|cover| cover.paintable().is_some()).count() == 2
    });
    // as wide as each other, and a cover takes the whole of its place
    let quiet = |image: &gtk::Image| (image.has_css_class("sem-capa"), image.pixel_size(), image.width());
    let shown = covers(&ui);
    assert_eq!(
        shown.iter().map(quiet).collect::<Vec<_>>(),
        [(false, 148, 148), (false, 148, 148), (true, 56, 148)]
    );
    // the page of an album
    for (album, expected) in [(2, (true, 56, 148)), (0, (false, 148, 148))] {
        grid.emit_by_name::<()>("activate", &[&(album as u32)]);
        wait(&context, 20, "the cover of the album", || {
            covers(&ui).first().is_some_and(|cover| quiet(cover) == expected)
        });
    }
}
