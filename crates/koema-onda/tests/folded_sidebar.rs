//! The side bar folded: as wide as one icon, with each icon in the middle of its row, at each size of the text, in
//! light and dark; and whole again when it opens. A private Broadway display, no window on any real screen.

mod common;
mod widgets;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, ui::Ui};
use widgets::*;

fn all_in(root: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut all = Vec::new();
    walk(root, &mut all);
    all
}

/// The middle of the first widget of `kind` in `inside`, across the side bar.
fn middle(kind: glib::Type, inside: &gtk::Widget, side: &gtk::Widget) -> f32 {
    let found = all_in(inside).into_iter().find(|one| one.type_().is_a(kind));
    let bounds = found.expect("it is there").compute_bounds(side).unwrap();
    bounds.x() + bounds.width() / 2.0
}

#[test]
fn folded_it_is_as_wide_as_an_icon_and_each_icon_is_in_the_middle() {
    setup();
    let broadway = Broadway::start(112);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    for (scale, dark) in [(1.0, false), (1.0, true), (1.5, false), (1.5, true)] {
        let what = format!("text {scale}, dark {dark}");
        let mut look = Look::new(dark);
        look.text_scale = scale;
        let ui = Ui::new(&app, &player_with_songs(3), &look);
        ui.window.set_default_size(1300, 800);
        ui.window.present();
        pump(&context, 700);
        // (with larger text it folds by itself in the room there is here)
        ui.fold(false);
        pump(&context, 500);
        let one = |class: &str| {
            let all = all_widgets(&ui.window);
            all.into_iter().find(|one| one.has_css_class(class)).unwrap()
        };
        let (side, brand) = (one("sidebar"), one("marca"));
        let rows: Vec<gtk::Widget> = all_in(&side)
            .into_iter()
            .filter(|one| one.is::<gtk::ListBoxRow>())
            .collect();
        assert_eq!(rows.len(), 4, "the pages and the settings");
        let places = || -> Vec<(f32, f32)> {
            let place = |of: &gtk::Widget| {
                let bounds = of.compute_bounds(&side).unwrap();
                (bounds.x(), bounds.y())
            };
            rows.iter().map(place).collect()
        };
        let open = (side.width(), brand.height(), places());

        ui.fold(true);
        wait(&context, 10, "it folds", || side.width() < open.0);
        pump(&context, 300);
        assert_eq!(side.width(), 50, "{what}");
        let centre = side.width() as f32 / 2.0;
        for row in &rows {
            assert_eq!(
                middle(gtk::ListBoxRow::static_type(), row, &side),
                centre,
                "{what}"
            );
            assert_eq!(middle(gtk::Image::static_type(), row, &side), centre, "{what}");
            let lit = row.compute_bounds(&side).unwrap();
            assert_eq!(
                (lit.width(), lit.height()),
                (42.0, 42.0),
                "{what}: a square is lit"
            );
        }
        let (mark, fold) = (brand.first_child().unwrap(), brand.last_child().unwrap());
        for part in [&mark, &fold] {
            assert_eq!(middle(part.type_(), part, &side), centre, "{what}");
        }
        let bottom = mark.compute_bounds(&side).unwrap();
        assert!(
            bottom.y() + bottom.height() <= fold.compute_bounds(&side).unwrap().y(),
            "{what}: the fold is under the mark"
        );

        ui.fold(false);
        wait(&context, 10, "it opens", || side.width() == open.0);
        pump(&context, 300);
        assert_eq!(
            (side.width(), brand.height(), places()),
            open,
            "{what}: open again"
        );
        ui.window.destroy();
    }
}
