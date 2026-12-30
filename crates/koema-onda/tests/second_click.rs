//! The second press of a double click on the button of a window that closes does not reach what is beneath. Two
//! plain windows on a private display, with a pointer that presses through all of GTK. (The windows of the program
//! itself are pressed in `second_click_kwin`, by hand: this display ends itself on some of their drawings.)

mod common;
#[path = "common/pointer.rs"]
mod pointer;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::ui::SecondClick;
use std::{rc::Rc, time::Duration};

/// The time of a double click the system has in this test, in milliseconds.
const DOUBLE: u32 = 1500;

#[test]
fn the_second_press_of_a_double_click_does_not_reach_what_is_beneath() {
    setup();
    let display = Broadway::start(104);
    display.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let pointer = pointer::Pointer::new(&display);
    pointer.resize(1280, 900);
    gtk::Settings::default()
        .unwrap()
        .set_gtk_double_click_time(DOUBLE as i32);
    let past = u64::from(DOUBLE) + 200;
    let mut now = 0;
    // the milliseconds between the presses by the display's clock, how late the program sees the second, and
    // whether it is taken: with no guard; the second of a double click, seen at once and by a program that was
    // busy; and a press of its own
    for (guarded, gap, late, taken) in [
        (false, 150, 0, true),
        (true, 150, 0, false),
        (true, 150, past, false),
        (true, DOUBLE + 100, past, true),
    ] {
        let beneath = gtk::Window::builder()
            .default_width(600)
            .default_height(400)
            .build();
        let row = gtk::CheckButton::with_label("a device");
        beneath.set_child(Some(&row));
        beneath.present();
        let above = gtk::Window::builder().transient_for(&beneath).modal(true).build();
        let go = gtk::Button::with_label("go on");
        above.set_child(Some(&go));
        let guard = guarded.then(Rc::<SecondClick>::default);
        if let Some(guard) = &guard {
            guard.watch(&beneath);
            guard.watch(&above);
        }
        go.connect_clicked({
            let above = above.clone();
            move |_| {
                guard.iter().for_each(|guard| guard.changes());
                above.close();
            }
        });
        above.present();
        pump(&context, 500);
        now += 60_000;
        pointer.click(&go, true, now);
        wait(&context, 20, "the window closes", || !above.is_visible());
        std::thread::sleep(Duration::from_millis(late));
        pointer.click(&row, false, now + gap);
        pump(&context, 300);
        assert_eq!(
            row.is_active(),
            taken,
            "guarded: {guarded}, {gap} ms after, seen {late} ms late"
        );
        beneath.destroy();
        pump(&context, 200);
    }
}
