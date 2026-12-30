//! A message of the Fila longer than eight lines scrolls inside itself: the window still fits a low screen, and what is
//! out of sight is reached by the keyboard and told to a screen reader. A private Broadway display, no window on any
//! real screen. The keys that scroll it are tried by hand in `notice_scroll_kwin.rs`: this display ends itself in the
//! frames of a scroll.

mod common;
mod names;
mod widgets;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, ui::Ui};
use names::*;
use widgets::*;

#[test]
fn a_long_message_scrolls_and_all_of_it_is_reached_and_told() {
    setup();
    let broadway = Broadway::start(110);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    // the last one is a single name of 400 letters, with nowhere to break it
    for lines in [8, 9, 12, 1] {
        let mut look = Look::new(true);
        look.text_scale = 1.5;
        let ui = Ui::new(&app, &player_with_songs(5), &look);
        ui.bar.freeze();
        ui.window.set_default_size(1000, 700);
        ui.window.present();
        pump(&context, 500);
        let all: Vec<_> = (1..=lines)
            .map(|at| format!("{at:02}.wav (não existe)"))
            .collect();
        let all = if lines == 1 {
            "MW".repeat(200)
        } else {
            all.join("\n")
        };
        ui.fila.say_left_out(&all);
        pump(&context, 500);
        let height = || ui.window.measure(gtk::Orientation::Vertical, 1000).0;
        let what = format!("{lines} lines: {} high", height());
        wait(&context, 10, &what, || height() <= 768 - 48);
        println!("{lines} lines: {} high", height());

        let text = all_widgets(&ui.window)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
            .find(|label| label.is_mapped() && label.text() == all)
            .unwrap();
        let scroll = text
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
            .unwrap();
        assert!(!text.layout().is_ellipsized(), "nothing is cut");
        let drawn = text.layout().line_count();
        assert!(drawn == lines || (lines == 1 && drawn > 8), "{drawn}");
        let lines = drawn;
        let line = text.layout().pixel_size().1 / lines;
        let close = all_widgets(&ui.window)
            .into_iter()
            .find(|widget| {
                widget.tooltip_text().as_deref() == Some("Fechar a mensagem")
                    // the Biblioteca has a notice of its own
                    && !widget.parent().unwrap().has_css_class("calma")
            })
            .unwrap();
        // what is seen: eight lines, the bar below, and the X
        wait(&context, 10, "eight lines are in sight", || {
            (8 * line..=8 * line + 8).contains(&scroll.height()) && scroll.can_focus() == (lines > 8)
        });
        for widget in [close.clone(), ui.bar.play.clone().upcast()] {
            let place = widget.compute_bounds(&ui.window).unwrap();
            assert!(
                place.y() + place.height() <= ui.window.height() as f32,
                "{place:?}"
            );
        }
        let adjustment = scroll.vadjustment();
        let focus = || gtk::prelude::GtkWindowExt::focus(&ui.window).unwrap();
        // Tab, from the buttons above to the first stop in the message
        ui.fila.open_files.grab_focus();
        let notice = scroll.parent().unwrap();
        for step in 0.. {
            if focus().is_ancestor(&notice) {
                break;
            }
            assert!(step < 10, "Tab comes to the message");
            ui.window.child_focus(gtk::DirectionType::TabForward);
        }
        if lines == 8 {
            assert_eq!(
                focus(),
                close,
                "with nothing to scroll the keyboard does not stop at the words"
            );
            assert!(!is_labelled(&scroll));
        } else {
            assert_eq!(focus(), scroll.clone().upcast::<gtk::Widget>());
            assert!(has_label(&scroll, &all), "told whole, not only what is in sight");
            assert!(adjustment.upper() >= f64::from(text.layout().pixel_size().1));
            ui.window.child_focus(gtk::DirectionType::TabForward);
            assert_eq!(focus(), close, "and the X comes next");
        }
        ui.window.destroy();
        pump(&context, 200);
    }
}
