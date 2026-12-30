//! After a window closes, a press counts as soon as the pointer has moved away from where it rested; after one opens, not
//! until the pause. A plain window on a private display, with a pointer that moves and presses through all of GTK.

mod common;
#[path = "common/pointer.rs"]
mod pointer;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::ui::SecondClick;
use pointer::Does;
use std::{cell::Cell, rc::Rc, time::Duration};

/// The time of a double click the system has in this test, in milliseconds, and how far a hand may move and still be at
/// rest, in pixels.
const DOUBLE: u32 = 1500;
const REST: i32 = 8;

/// What the pointer does after a window closes.
#[derive(Clone, Copy)]
enum Step {
    /// It goes this far from where it was at first.
    To(f32),
    /// It is seen first in another window, the one that is going away.
    Elsewhere,
    /// Another one closes.
    Again,
}
use Step::*;

const CLOSES: &[fn(&SecondClick)] = &[SecondClick::closes];
const OPENS: &[fn(&SecondClick)] = &[SecondClick::changes];

#[test]
fn a_press_counts_once_the_pointer_has_moved_away_from_where_a_window_closed() {
    setup();
    let display = Broadway::start(181);
    display.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let hand = pointer::Pointer::new(&display);
    hand.resize(1280, 900);
    let system = gtk::Settings::default().unwrap();
    system.set_gtk_double_click_time(DOUBLE as i32);
    system.set_gtk_dnd_drag_threshold(REST);

    let mut now = 60_000;
    let mut wrong = Vec::new();
    // what the windows are told; where the pointer goes, from where it rests; how many of three presses that come
    // together count
    for (what, told, way, wanted) in [
        ("closes, at rest", CLOSES, &[][..], 0),
        ("closes, a tremble", CLOSES, &[To(3.0)], 0),
        // never far from where it was, however long the way
        (
            "closes, a long tremble",
            CLOSES,
            &[To(5.0), To(-5.0), To(5.0), To(-5.0), To(0.0)],
            0,
        ),
        ("closes, as far as a rest goes", CLOSES, &[To(8.0)], 0),
        ("closes, one more", CLOSES, &[To(4.0), To(9.0)], 3),
        ("closes, away", CLOSES, &[To(60.0)], 3),
        ("closes, away, by a finger", CLOSES, &[To(60.0)], 0),
        ("closes, seen in another before", CLOSES, &[Elsewhere], 0),
        ("closes, away, and another closes", CLOSES, &[To(60.0), Again], 0),
        ("closes, away and back", CLOSES, &[To(60.0), To(0.0)], 3),
        ("opens, away", OPENS, &[To(60.0)], 0),
        (
            "closes and opens, away",
            &[SecondClick::closes, SecondClick::changes],
            &[To(60.0)],
            0,
        ),
        (
            "opens and closes, away",
            &[SecondClick::changes, SecondClick::closes],
            &[To(60.0)],
            0,
        ),
    ] {
        let window = gtk::Window::builder()
            .default_width(900)
            .default_height(600)
            .build();
        let button = gtk::Button::with_label("next");
        window.set_child(Some(&button));
        let pressed = Rc::<Cell<usize>>::default();
        let count = pressed.clone();
        button.connect_clicked(move |_| count.set(count.get() + 1));
        let guard = Rc::new(SecondClick::default());
        guard.watch(&window);
        window.present();
        pump(&context, 500);
        let (x, y) = (button.width() as f32 / 2.0, button.height() as f32 / 2.0);
        now += 60_000;
        let other = gtk::Window::builder()
            .default_width(400)
            .default_height(300)
            .build();
        other.set_child(Some(&gtk::Label::new(Some("going away"))));
        guard.watch(&other);
        if way.iter().any(|step| matches!(step, Elsewhere)) {
            other.present();
            pump(&context, 500);
        }
        for tell in told {
            tell(&guard);
        }
        let mut at = x;
        // the window beneath is entered where the pointer is
        if !way.iter().any(|step| matches!(step, Elsewhere)) {
            hand.at(&button, (at, y), false, now + 20, Does::Enters);
        }
        for step in way {
            match step {
                To(far) => {
                    at = x + far;
                    hand.at(&button, (at, y), false, now + 30, Does::Moves);
                }
                Again => guard.closes(),
                Elsewhere => {
                    let label = other.child().unwrap();
                    hand.at(&label, (20.0, 20.0), true, now + 20, Does::Enters);
                    pump(&context, 30);
                    hand.at(&button, (at, y), false, now + 25, Does::Enters);
                }
            }
            pump(&context, 30);
        }
        let press = if what.ends_with("finger") {
            Does::Touches
        } else {
            Does::Presses
        };
        for turn in 0..3 {
            hand.at(&button, (at, y), false, now + 60 + turn * 150, press);
            pump(&context, 60);
        }
        let together = pressed.get();
        // one after the pause always counts
        std::thread::sleep(Duration::from_millis(u64::from(DOUBLE) + 100));
        hand.at(&button, (at, y), false, now + 5000, press);
        wait(&context, 5, "the press after the pause", || {
            pressed.get() > together
        });
        println!("{what}: {together} of 3");
        if together != wanted {
            wrong.push(format!("{what}: {together} of 3 count, not {wanted}"));
        }
        other.destroy();
        window.destroy();
        pump(&context, 200);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
