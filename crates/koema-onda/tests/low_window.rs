//! The bar of the main window floats only where there is height for it: in a lower window it touches the three edges,
//! as it does in a narrow one. On a private display; how it looks is in the pictures, and a whole low screen is in
//! `low_screen_kwin.rs`.

mod common;
mod widgets;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    ui::{Page, Ui},
};
use widgets::*;

/// The room under a widget, down to the end of the window.
fn under(ui: &Ui, widget: &impl IsA<gtk::Widget>) -> i32 {
    let bounds = widget.compute_bounds(&ui.window).unwrap();
    ui.window.height() - (bounds.y() + bounds.height()).round() as i32
}

#[test]
fn the_bar_floats_only_where_there_is_height_for_it() {
    setup();
    let broadway = Broadway::start(178);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();

    for (scale, high, floats) in [
        (1.0, 760, true),
        (1.0, 679, true),
        (1.0, 678, false),
        (1.25, 705, true),
        (1.25, 704, false),
        (1.5, 730, true),
        (1.5, 729, false),
    ] {
        let what = format!("text {scale}, {high} high");
        let mut look = Look::new(true);
        look.text_scale = scale;
        let ui = Ui::new(&app, &player_with_songs(3), &look);
        ui.bar.freeze();
        ui.window.set_default_size(1000, high);
        ui.window.present();
        // the window goes to its size, and then what follows the size does
        pump(&context, 700);
        // (with larger text it folds by itself at this width, and folded the bar never floats)
        ui.fold(false);
        pump(&context, 500);
        assert_eq!(ui.window.height(), high, "{what}");
        let room = if floats { 12 } else { 0 };
        wait(&context, 10, &format!("{what}: {room} under the bar"), || {
            under(&ui, &ui.bar.root) == room
        });
        // from the height that is just enough: no more is asked of the window than it needs, and no less.
        // only once the bar is in its place: before it, what is asked is still with the bar at the edges, 3 less
        if [679, 705, 730].contains(&high) {
            let needs = ui.window.measure(gtk::Orientation::Vertical, ui.window.width()).0;
            assert_eq!(
                needs + 12,
                high,
                "{what}: what it needs, and the room under the bar"
            );
        }

        // what is laid out next (the private display may draw it late, so here only what was asked for)
        let floating = || {
            let after = ui.bar.root.next_sibling();
            let room = after.is_some_and(|room| room.is_visible());
            assert_eq!(
                room,
                !ui.bar.root.has_css_class("estreita") && ui.bar.root.is_visible()
            );
            room
        };
        assert_eq!(floating(), floats, "{what}");
        // folding and opening the side bar does not make it float where it has no height
        ui.fold(true);
        assert!(!floating(), "{what}, folded");
        ui.fold(false);
        assert_eq!(floating(), floats, "{what}, open again");
        // the page of the video has a bar of its own, and goes down to the end
        ui.show(Page::Video);
        assert!(!floating(), "{what}, the video");
        ui.show(Page::Fila);
        assert_eq!(floating(), floats, "{what}, back");
        ui.window.destroy();
        pump(&context, 100);
    }
}
