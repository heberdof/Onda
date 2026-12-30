//! The Fila makes only the rows near the screen: what it shows after it scrolled is still each track's own. On a private
//! display, no window on any real screen, no sound.

mod common;
mod names;
mod widgets;

use std::path::Path;

use common::*;
use gtk::{gdk, prelude::*};
use gtk4 as gtk;
use koema_onda::{look::Look, player::Player, track::Track, ui::Ui};
use names::is_selectable;
use widgets::*;

/// How many tracks an album has.
const ALBUM: usize = 10;

/// The size of the cover of an album: each has its own.
fn size(album: usize) -> (i32, i32) {
    (80, 11 + (album % 60) as i32)
}

/// Whether the rows on the screen are of the tracks their numbers say, with their covers. The first and the last.
fn shown(ui: &Ui) -> (usize, usize) {
    let mut seen = Vec::new();
    for line in on_screen(&list_of(&ui.window, false)) {
        let mut parts = Vec::new();
        walk(&line, &mut parts);
        let texts: Vec<_> = parts
            .iter()
            .filter_map(|part| part.downcast_ref::<gtk::Label>())
            .collect();
        let number: usize = texts[0].text().parse().unwrap();
        assert!(
            texts.iter().any(|text| text.text() == format!("Faixa {number}")),
            "the title of {number}"
        );
        assert!(
            !is_selectable(&line.parent().unwrap()),
            "{number} is played, not selected"
        );
        let cover = parts.iter().find(|part| part.has_css_class("faixa-capa"));
        let cover = cover
            .and_then(|part| part.downcast_ref::<gtk::Image>())
            .unwrap()
            .paintable();
        let cover = cover.expect("a cover").downcast::<gdk::Texture>().unwrap();
        let its = size((number - 1) / ALBUM);
        assert_eq!((cover.width(), cover.height()), its, "the cover of {number}");
        seen.push(number);
    }
    assert!(
        seen.windows(2).all(|two| two[1] == two[0] + 1),
        "in their order: {seen:?}"
    );
    (seen[0], *seen.last().unwrap())
}

#[test]
fn a_long_fila_shows_each_track_as_it_is_when_it_scrolls_there_and_back() {
    const TRACKS: usize = 3000;
    setup();
    let broadway = Broadway::start(99);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1000, 800);
    ui.window.present();
    assert!(!ui.fila.clear.is_sensitive(), "there is nothing to clear yet");
    let dir = temp();
    let covers: Vec<_> = (0..TRACKS / ALBUM)
        .map(|album| {
            let (width, height) = size(album);
            let rgb = gdk::gdk_pixbuf::Colorspace::Rgb;
            let picture = gdk::gdk_pixbuf::Pixbuf::new(rgb, false, 8, width, height).unwrap();
            picture.fill(0x2060_A0FF);
            let path = dir.path().join(format!("{album}.png"));
            picture.savev(&path, "png", &[]).unwrap();
            path
        })
        .collect();
    let track = |at: usize| Track {
        title: format!("Faixa {}", at + 1),
        cover: Some(covers[at / ALBUM].clone()),
        read: true,
        ..Track::from_path(Path::new("/nowhere/a.flac"))
    };
    player.append((0..TRACKS).map(track).collect());
    wait(&context, 20, "there is something to clear", || {
        ui.fila.clear.is_sensitive()
    });
    pump(&context, 800);
    let first = shown(&ui);
    assert_eq!(first.0, 1);
    let place = fila_card(&ui.window).vadjustment();
    for part in [0.25, 0.5, 0.75, 1.0, 0.6, 0.3, 0.0] {
        place.set_value((place.upper() - place.page_size()) * part);
        drawn(&ui.window, &context);
        let (from, to) = shown(&ui);
        let about = (TRACKS as f64 * part) as usize;
        assert!(from.abs_diff(about) < 20, "{from} to {to} are shown at {part}");
        let made = ui.fila.rows_made();
        assert!(
            (to - from..=300).contains(&made),
            "only the rows near the screen are made: {made}"
        );
        assert_eq!(
            made,
            fila_lines(&ui.window).len(),
            "and nothing is kept of the others"
        );
    }
    assert_eq!(shown(&ui), first);
}
