//! Clicks on the windows of Onda that close over the main one, through a real compositor: a KWin of the test's own,
//! with no screen (`--virtual`), on a private bus and in private folders, and a pointer that speaks KWin's
//! protocol for tests. Devices of the test's own, no sound.
//!
//! By hand, on a computer that has `kwin_wayland`:
//!
//! ```sh
//! cargo test --offline --locked -p koema-onda --test second_click_kwin -- --ignored --nocapture
//! ```

mod common;
mod kwin;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, track::Repeat, ui::Page};
use kwin::Mouse;
use onda_exclusivo::Listed;
use refused::Scene;
use std::time::Instant;

/// A key by its number in Linux, down and up.
const ENTER: u32 = 28;
const ESCAPE: u32 = 1;
const SPACE: u32 = 57;

fn lit(widget: &impl IsA<gtk::Widget>) -> bool {
    widget.state_flags().contains(gtk::StateFlags::PRELIGHT)
}

fn rows(s: &Scene) -> Vec<gtk::CheckButton> {
    let mut rows = Vec::new();
    let mut child = s.ui.settings.list.first_child();
    while let Some(row) = child {
        rows.extend(row.downcast_ref::<gtk::CheckButton>().cloned());
        child = row.next_sibling();
    }
    rows
}

/// Where the pointer is inside `button`, over a row of the list beneath: found by going over the screen, as
/// nobody but KWin knows where it put the window.
fn find(mouse: &mut Mouse, context: &glib::MainContext, button: &impl IsA<gtk::Widget>) -> (i32, i32) {
    for y in (100..860).step_by(12) {
        for x in (300..1200).step_by(24) {
            mouse.go(x, y);
            pump(context, 12);
            if lit(button) {
                // well inside, and not lit late by a place it has already left
                mouse.go(x + 12, y + 8);
                pump(context, 200);
                if lit(button) {
                    return (x + 12, y + 8);
                }
            }
        }
    }
    panic!("the button is nowhere on the screen");
}

#[test]
#[ignore = "by hand: it needs kwin_wayland"]
fn a_double_click_answers_nothing_in_a_window_that_opens_and_chooses_nothing_beneath_one_that_closes() {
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
    // how long each press is held, the time to a second click, and whether the row beneath is chosen
    // and how long the program is busy right after the second one, which was made in time and is seen late
    for (held, second, busy, chooses) in [
        (50, None, 0, false),
        (30, Some(60), 0, false),
        (30, Some(200), 0, false),
        (30, Some(200), 900, false),
        (30, Some(1200), 0, true),
    ] {
        // a computer that stops between two clicks makes a pause, and the click after it is right to choose: again then
        let laps = |window: &'static str| (1..=3).map(move |lap| (window, lap));
        let mut done = "";
        for (window, lap) in ["warning", "question", "small"].into_iter().flat_map(laps) {
            if done == window {
                continue;
            }
            let what = format!("{window}, held {held} ms, second click after {second:?}, busy {busy} ms");
            let s = refused::scene(&app, &Look::new(true), (1280, 900));
            s.ui.window.maximize();
            s.player.set_settings_home(s.dir.path().to_path_buf());
            s.player.set_device_lister(|| {
                (0..12)
                    .map(|n| Listed {
                        name: format!("device-{n}"),
                        label: format!("Conversor {n}"),
                        kind: None,
                    })
                    .collect()
            });
            let button = if window == "small" {
                s.ui.mini.back.clone()
            } else if window == "question" {
                s.ask();
                s.ui.asking().unwrap().skip
            } else {
                choose_exclusive(&s.ui);
                s.player.play();
                wait(&s.context, 20, "the volume warning", || s.ui.warning().is_some());
                s.ui.warning().unwrap().go
            };
            s.ui.show(Page::Settings);
            if window == "small" {
                s.ui.enter_mini();
            }
            pump(&s.context, 800);
            let before = s.player.chosen_settings().device;
            find(&mut mouse, &s.context, &button);
            mouse.click(&s.context, held);
            // the second of a double click, and the third of a triple one
            let third = second.filter(|_| !chooses && busy == 0);
            let mut last = Instant::now();
            let mut gap = 0;
            for after in second.into_iter().chain(third) {
                pump(&s.context, after);
                gap = gap.max(last.elapsed().as_millis());
                last = Instant::now();
                if busy > 0 {
                    mouse.click_now();
                    std::thread::sleep(std::time::Duration::from_millis(busy));
                } else {
                    mouse.click(&s.context, held);
                }
            }
            let moved = s.ui.second_click.has_moved();
            pump(&s.context, 1200);
            assert!(
                s.ui.warning().is_none() && s.ui.asking().is_none() && !s.ui.is_mini(),
                "{what}"
            );
            assert!(rows(&s).iter().any(lit), "{what}: a row is beneath the pointer");
            let chose = s.player.chosen_settings().device != before;
            let double = u128::from(s.ui.window.settings().gtk_double_click_time().unsigned_abs());
            let stopped = gap > double && !chooses;
            if !stopped {
                done = window;
            }
            let what = format!(
                "{what}: chose {chose} (the pointer moved: {moved:?}; {gap} ms at most between two; stopped: {stopped})"
            );
            println!("{what}");
            if stopped && lap < 3 {
                println!(
                    "  made again, lap {lap} of 3: the test sent a click {gap} ms after the one before, and {double} are a pause"
                );
            }
            if stopped && lap == 3 {
                wrong.push(format!("no valid lap in 3: {what}"));
            } else if !stopped && chose != chooses {
                wrong.push(what);
            }
            // else the question of a song the device refuses opens in the next scene, and takes its presses
            s.player.clear();
            s.ui.window.destroy();
            pump(&s.context, 400);
        }
    }
    // the click that opens the volume warning, and a second one that falls on "go on"
    let playing = || {
        let s = refused::scene(&app, &Look::new(true), (1280, 900));
        s.ui.window.maximize();
        s.player.set_settings_home(s.dir.path().to_path_buf());
        // the Fila is short, and with nothing playing there is no warning to give
        s.player.set_repeat(Repeat::Queue);
        s.player.play();
        s.ui.show(Page::Settings);
        pump(&s.context, 1000);
        s
    };
    let opens = |s: &Scene| wait(&s.context, 20, "the volume warning", || s.ui.warning().is_some());
    let s = playing();
    choose_exclusive(&s.ui);
    opens(&s);
    let place = find(&mut mouse, &s.context, &s.ui.warning().unwrap().go);
    s.ui.warning().unwrap().cancel.emit_clicked();
    pump(&s.context, 1200);
    let mode = find(&mut mouse, &s.context, &s.ui.settings.exclusive);
    // the keyboard and a screen reader answer at once
    for (what, key) in [
        ("Enter", Some(ENTER)),
        ("Space", Some(SPACE)),
        ("Escape", Some(ESCAPE)),
        ("activate", None),
    ] {
        choose_exclusive(&s.ui);
        opens(&s);
        let window = s.ui.warning().unwrap().window;
        wait(&s.context, 20, "the warning has the keyboard", || {
            window.is_active()
        });
        let early = s.ui.second_click.is_second(0, 400);
        match key {
            Some(key) => mouse.key(key),
            None => assert!(s.ui.warning().unwrap().go.activate()),
        }
        pump(&s.context, 500);
        println!("{what}: early {early}, answered {}", s.ui.warning().is_none());
        if !early || s.ui.warning().is_some() {
            wrong.push(what.into());
        }
        s.ui.settings.shared.set_active(true);
        pump(&s.context, 1200);
    }
    s.player.clear();
    s.ui.window.destroy();
    // each on a new window, as the answer "go on" is not asked for again
    for (second, answers) in [(60, false), (200, false), (1200, true)] {
        for lap in 1..=3 {
            let s = playing();
            let over = (0..50).any(|n| {
                mouse.go(mode.0 + n % 2, mode.1);
                pump(&s.context, 100);
                lit(&s.ui.settings.exclusive)
            });
            assert!(over, "the pointer is over the mode");
            let first = Instant::now();
            mouse.click(&s.context, 30);
            pump(&s.context, second);
            mouse.go(place.0, place.1);
            let gap = first.elapsed().as_millis();
            mouse.click(&s.context, 30);
            pump(&s.context, 600);
            assert!(
                s.ui.settings.exclusive.is_active(),
                "the first click was on the mode"
            );
            let answered = s.ui.warning().is_none();
            let double = u128::from(s.ui.window.settings().gtk_double_click_time().unsigned_abs());
            let stopped = gap > double && !answers;
            let what = format!(
                "the warning opens, second click after {second} ms: answered {answered} ({gap} ms between the two; stopped: {stopped})"
            );
            println!("{what}");
            if let Some(warning) = s.ui.warning() {
                warning.cancel.emit_clicked();
            }
            // else its question opens over the next one, as in the scenes before
            s.player.clear();
            s.ui.window.destroy();
            pump(&s.context, 400);
            if stopped && lap < 3 {
                println!(
                    "  made again, lap {lap} of 3: the test sent a click {gap} ms after the one before, and {double} are a pause"
                );
                continue;
            }
            if stopped {
                wrong.push(format!("no valid lap in 3: {what}"));
            } else if answered != answers {
                wrong.push(what);
            }
            break;
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
