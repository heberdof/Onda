//! Presses that come fast on a button of the window of Onda: all of them count, but for those right after one of its
//! windows opened or closed, which are lost until there is a pause as long as a double click (keys are not), or, after one
//! closed, until the pointer has moved away from where it rested. Through a real
//! compositor: a KWin of the test's own, with no screen, on a private bus and in private folders. Devices of the
//! test's own, no sound.
//!
//! By hand, on a computer that has `kwin_wayland`:
//!
//! ```sh
//! cargo test --offline --locked -p koema-onda --test hurried_presses_kwin -- --ignored --nocapture
//! ```

mod common;
mod kwin;

use std::{cell::Cell, rc::Rc, time::Instant};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, ui::Page};
use kwin::Mouse;
use refused::Scene;

/// How many come together, and the milliseconds from one to the next: less than a double click.
const MANY: usize = 5;
const APART: u64 = 150;
/// The key of the right arrow, by its number in Linux.
const RIGHT: u32 = 106;

fn lit(widget: &impl IsA<gtk::Widget>) -> bool {
    widget.state_flags().contains(gtk::StateFlags::PRELIGHT)
}

/// Goes to the middle of `widget`: its window fills the screen or is in the middle of it, and the pointer tells when it
/// is there. It says where that is on the screen.
fn point(mouse: &mut Mouse, context: &glib::MainContext, widget: &gtk::Widget) -> (i32, i32) {
    let native = widget.native().unwrap();
    let window = native.compute_bounds(&native).unwrap();
    let place = widget.compute_bounds(&native).unwrap();
    let left = (1280.0 - window.width()) / 2.0 + place.x() + place.width() / 2.0;
    let top = (900.0 - window.height()) / 2.0 + place.y() + place.height() / 2.0;
    let near = [0, 8, -8, 16, -16, 24, -24, 32, -32, 48, -48];
    for (dy, dx) in near.iter().flat_map(|dy| near.iter().map(move |dx| (dy, dx))) {
        mouse.go(left as i32 + dx, top as i32 + dy);
        pump(context, 30);
        if lit(widget) {
            pump(context, 150);
            return (left as i32 + dx, top as i32 + dy);
        }
    }
    panic!("the button is nowhere on the screen");
}

fn ask(s: &Scene) {
    choose_exclusive(&s.ui);
    s.player.play();
    wait(&s.context, 20, "the volume warning", || s.ui.warning().is_some());
}

/// Goes from one place to the other as a hand does, not at one leap.
fn walk(mouse: &mut Mouse, context: &glib::MainContext, from: (i32, i32), to: (i32, i32)) {
    const STEPS: i32 = 8;
    for step in 1..=STEPS {
        let part = |from: i32, to: i32| from + (to - from) * step / STEPS;
        mouse.go(part(from.0, to.0), part(from.1, to.1));
        pump(context, 8);
    }
}

/// The question of a refused track, up to the moment it opens.
fn question(s: &Scene) {
    ask(s);
    s.ui.warning().unwrap().go.emit_clicked();
    wait(&s.context, 120, "the question", || s.ui.asking().is_some());
}

#[test]
#[ignore = "by hand: it needs kwin_wayland"]
fn presses_that_come_fast_all_count_but_those_with_no_pause_nor_move_after_a_window_changed() {
    setup();
    let bus = Bus::start("kwin");
    let (_kwin, socket) = kwin::start(&bus);
    gtk::init().expect("GTK starts on the KWin of the test");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let mut mouse = Mouse::new(&socket);
    let mut wrong = Vec::new();
    // the big window comes back from the small one where the compositor puts it, and not only filling the screen: with
    // the pointer still, it is not to look as if the pointer had moved
    for (width, height) in [(1280, 900), (1100, 800), (800, 600)] {
        let s = refused::scene(&app, &Look::new(true), (width, height));
        s.player.set_settings_home(s.dir.path().to_path_buf());
        mouse.go(636, 440);
        mouse.go(640, 450);
        pump(&s.context, 800);
        for turn in 1..=3 {
            s.ui.enter_mini();
            pump(&s.context, 1200);
            s.ui.leave_mini();
            pump(&s.context, 1200);
            // with a pointer nobody saw yet, the first place seen is where it rests; then a tremble is not a move
            let seen = s.ui.second_click.has_moved();
            mouse.go(641, 451);
            pump(&s.context, 100);
            mouse.go(640, 450);
            pump(&s.context, 100);
            let moved = s.ui.second_click.has_moved();
            let size = (s.ui.window.width(), s.ui.window.height());
            println!("back from the small window at {size:?}, turn {turn}: moved: {seen:?}, then {moved:?}");
            if seen == Some(true) || moved != Some(false) {
                wrong.push(format!(
                    "back at {size:?}, turn {turn}: moved: {seen:?}, then {moved:?}"
                ));
            }
        }
        s.player.clear();
        s.ui.window.destroy();
        pump(&s.context, 400);
    }
    // what happens, and what the pointer does then: it stays, it trembles, or it comes to the button from elsewhere
    let hands = |change: &str| if change == "nothing" { 1 } else { 3 };
    for (change, hand) in [
        "nothing",
        "the small window closes",
        "the warning closes",
        "the question closes",
        "the small window opens",
        "the warning opens",
        "the question opens",
    ]
    .into_iter()
    .flat_map(|change| {
        ["stays", "trembles", "comes"]
            .map(|hand| (change, hand))
            .into_iter()
            .take(hands(change))
    }) {
        // the window with the button is the big one, or the one that opens
        let buttons: &[&str] = if change.ends_with("opens") {
            &["its own"]
        } else if change == "the question closes" {
            // the track it leaves to is the last one: there is no next; and Onda has no volume of its own in the
            // exclusive mode
            &["10 s", "play"]
        } else {
            &["next", "10 s", "play", "volume, by the keys"]
        };
        for name in buttons {
            // the keys have no pointer
            if name.ends_with("keys") && hand != "stays" {
                continue;
            }
            let place;
            // where it comes from: beside the button
            let beside = |(x, y): (i32, i32)| (x - 90, y);
            let scene = || {
                let s = refused::scene(&app, &Look::new(true), (1280, 900));
                s.ui.window.maximize();
                s.player.set_settings_home(s.dir.path().to_path_buf());
                s.ui.show(Page::Fila);
                pump(&s.context, 800);
                s
            };
            let mut s = scene();
            let open = |s: &Scene| match change {
                "the small window opens" | "the small window closes" => s.ui.enter_mini(),
                "the warning opens" | "the warning closes" => ask(s),
                _ => question(s),
            };
            let pressed = Rc::<Cell<usize>>::default();
            let count = |button: &gtk::Button| {
                let pressed = pressed.clone();
                button.connect_clicked(move |_| pressed.set(pressed.get() + 1));
            };
            let own = |s: &Scene| match change {
                "the small window opens" => s.ui.mini.back.clone(),
                "the warning opens" => s.ui.warning().unwrap().go,
                _ => s.ui.asking().unwrap().skip,
            };
            let keys = name.ends_with("keys");
            let bar: Option<gtk::Widget> = match *name {
                "next" => Some(s.ui.bar.next.clone().upcast()),
                "10 s" => Some(s.ui.bar.forward.clone().upcast()),
                "play" => Some(s.ui.bar.play.clone().upcast()),
                "its own" => None,
                _ => Some(s.ui.bar.volume.clone().upcast()),
            };
            if let Some(button) = &bar {
                place = point(&mut mouse, &s.context, button);
                if hand == "comes" {
                    let (x, y) = beside(place);
                    mouse.go(x, y);
                }
                match button.downcast_ref::<gtk::Button>() {
                    Some(button) => count(button),
                    None => {
                        s.ui.bar.volume.set_value(0.5);
                        let pressed = pressed.clone();
                        let changed = move |_: &gtk::Scale| pressed.set(pressed.get() + 1);
                        s.ui.bar.volume.connect_value_changed(changed);
                    }
                }
                if change != "nothing" {
                    open(&s);
                }
                pump(&s.context, 1200);
                match change {
                    "nothing" => {}
                    "the small window closes" => s.ui.leave_mini(),
                    "the warning closes" => s.ui.warning().unwrap().cancel.emit_clicked(),
                    _ => s.ui.asking().unwrap().skip.emit_clicked(),
                }
                if name.ends_with("keys") {
                    button.grab_focus();
                }
            } else {
                open(&s);
                pump(&s.context, 800);
                place = point(&mut mouse, &s.context, own(&s).upcast_ref());
                if hand == "comes" {
                    let (x, y) = beside(place);
                    mouse.go(x, y);
                }
                // it opens again in the same place, with the pointer there; a question is asked once in a scene
                if change == "the small window opens" {
                    s.ui.leave_mini();
                    pump(&s.context, 1200);
                } else {
                    s.ui.window.destroy();
                    pump(&s.context, 400);
                    s = scene();
                }
                open(&s);
                count(&own(&s));
            }
            let begun = Instant::now();
            pump(&s.context, 60);
            match hand {
                "comes" => walk(&mut mouse, &s.context, beside(place), place),
                "trembles" => {
                    for (dx, dy) in [(3, 0), (0, 3), (-3, 0), (0, 0)] {
                        mouse.go(place.0 + dx, place.1 + dy);
                        pump(&s.context, 8);
                    }
                }
                _ => {}
            }
            let before = pressed.replace(0);
            assert_eq!(before, 0, "{change}, {name}: nothing pressed yet");
            let press = |mouse: &mut Mouse| {
                if keys {
                    mouse.key(RIGHT);
                    pump(&s.context, 30);
                } else {
                    mouse.click(&s.context, 30);
                }
            };
            // a computer that stops makes a pause of its own, and a press after it is right to count
            let (mut last, mut gap) = (begun, 0);
            for _ in 0..MANY {
                gap = gap.max(last.elapsed().as_millis());
                last = Instant::now();
                press(&mut mouse);
                pump(&s.context, APART - 30);
            }
            let together = pressed.get();
            pump(&s.context, 700);
            let took = begun.elapsed().as_millis();
            press(&mut mouse);
            pump(&s.context, 400);
            let after = pressed.get() - together;
            let double = u128::from(s.ui.window.settings().gtk_double_click_time().unsigned_abs());
            let stopped = if gap > double {
                "; the computer stopped, and that is a pause: run it again"
            } else {
                ""
            };
            let what = format!(
                "{change}, the pointer {hand}, {name}: {together} of {MANY} count, and {after} after a pause ({took} ms, {gap} at most between two{stopped})"
            );
            println!("{what}");
            let away = change.ends_with("closes") && hand == "comes";
            let expected = if change == "nothing" || keys || away {
                MANY
            } else {
                0
            };
            if (together, after) != (expected, 1) {
                wrong.push(what);
            }
            // else the question of a song the device refuses opens in the next scene, and takes its presses
            s.player.clear();
            s.ui.window.destroy();
            pump(&s.context, 400);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
