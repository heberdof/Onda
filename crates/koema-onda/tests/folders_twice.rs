//! The row of a folder that leaves the settings gives its place to the next one, and to the pointer and the keyboard that
//! were on it: what is pressed twice, or held, takes out one folder. On a private display, with a pointer and keys that go
//! through all of GTK. The folders are only names.

mod common;
#[path = "common/pointer.rs"]
mod pointer;

use std::{cell::Cell, fs, rc::Rc, time::Duration};

use common::*;
use gtk::{
    gdk::{EventType, Key},
    prelude::*,
};
use gtk4 as gtk;
use koema_onda::{
    config,
    ui::{Biblioteca, FoldersSection, SecondClick},
};

/// The time of a double click the system has in this test, in milliseconds.
const DOUBLE: u32 = 1500;

fn buttons(section: &FoldersSection, of: &str) -> Vec<gtk::Button> {
    fn walk(widget: &gtk::Widget, of: &str, found: &mut Vec<gtk::Button>) {
        let button = widget.downcast_ref::<gtk::Button>();
        found.extend(button.filter(|one| one.label().as_deref() == Some(of)).cloned());
        let mut child = widget.first_child();
        while let Some(part) = child {
            walk(&part, of, found);
            child = part.next_sibling();
        }
    }
    let mut found = Vec::new();
    walk(section.root().upcast_ref(), of, &mut found);
    found
}

#[test]
fn what_is_pressed_twice_or_held_takes_out_one_folder() {
    setup();
    // the system names a folder of music
    fs::write(
        barrier_root().join("config/user-dirs.dirs"),
        "XDG_MUSIC_DIR=\"$HOME/Músicas\"\n",
    )
    .unwrap();
    let display = Broadway::start(119);
    display.use_in_this_process();
    unsafe { std::env::set_var("GDK_DEBUG", "no-portals") };
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let hand = pointer::Pointer::new(&display);
    hand.resize(1280, 900);
    let system = gtk::Settings::default().unwrap();
    system.set_gtk_double_click_time(DOUBLE as i32);

    let home = temp();
    fs::create_dir(home.path().join("onda")).unwrap();
    let biblioteca = Biblioteca::default();
    biblioteca.set_settings_home(home.path());
    let second_click = Rc::<SecondClick>::default();
    let section = FoldersSection::new(&biblioteca, &second_click);
    let window = gtk::Window::builder()
        .default_width(900)
        .default_height(700)
        .child(section.root())
        .build();
    second_click.watch(&window);
    window.present();
    let begin = || {
        let all = "[library]\nfolders = [\"/no/A\", \"/no/B\", \"/no/C\", \"/no/D\"]\n";
        fs::write(home.path().join("onda/config.toml"), all).unwrap();
        // what the one before did is forgotten
        std::thread::sleep(Duration::from_millis(u64::from(DOUBLE) + 100));
        section.refresh();
        pump(&context, 600);
        assert_eq!(buttons(&section, "Retirar").len(), 4);
    };
    let left = || {
        let list = config::library_folders(home.path()).unwrap().unwrap().list;
        let name = |path: std::path::PathBuf| path.file_name().unwrap().to_string_lossy().into_owned();
        list.into_iter().map(name).collect::<String>()
    };
    let first = || buttons(&section, "Retirar")[0].clone();
    // what was pressed has been let go in the window: a press that is to do nothing has come, too
    let heard = Rc::<Cell<u32>>::default();
    let events = gtk::EventControllerLegacy::new();
    events.set_propagation_phase(gtk::PropagationPhase::Capture);
    events.connect_event({
        let heard = heard.clone();
        move |_, event| {
            if let EventType::ButtonRelease | EventType::KeyRelease = event.event_type() {
                heard.set(heard.get() + 1);
            }
            glib::Propagation::Proceed
        }
    });
    window.add_controller(events);
    // sends it, and stays until all of it was done: a button pressed by Enter acts a quarter of a second later
    let done = |send: &dyn Fn()| {
        let before = heard.get();
        send();
        wait(&context, 20, "it is let go", || heard.get() > before);
        pump(&context, 400);
        while context.iteration(false) {}
    };
    let press = |by: Option<Key>, at: u32| {
        done(&|| match by {
            None => hand.click(&first(), false, at),
            Some(key) => {
                hand.key(key, true, at);
                hand.key(key, false, at + 40);
            }
        });
    };
    let quiet = || std::thread::sleep(Duration::from_millis(u64::from(DOUBLE) + 100));
    let mut wrong = Vec::new();
    let mut is = |by: Option<Key>, what: &str, wanted: &str| {
        if left() != wanted {
            wrong.push(format!("{by:?}, {what}: {} stay, not {wanted}", left()));
        }
    };

    // the pointer (no key) and the two keys: three presses that come together, and one of its own. The third is more
    // than the time of a double click after the first, by the display's clock and by ours
    let mut now = 60_000;
    for by in [None, Some(Key::Return), Some(Key::space)] {
        now += 60_000;
        begin();
        if by.is_some() {
            assert!(first().grab_focus());
            pump(&context, 200);
        }
        press(by, now);
        is(by, "once", "BCD");
        if by.is_some() {
            assert!(first().is_focus(), "the keyboard is on the next one");
        }
        for (what, after) in [("twice", 1000), ("three times", 2000)] {
            pump(&context, 1000);
            if by.is_none() {
                // it goes away and comes back: a folder that leaves is not a window that closes, and only the pause counts
                hand.at(
                    &first(),
                    (-60.0, 5.0),
                    false,
                    now + after - 20,
                    pointer::Does::Moves,
                );
            }
            press(by, now + after);
            is(by, what, "BCD");
        }
        quiet();
        press(by, now + 10 * DOUBLE);
        is(by, "again", "CD");
    }

    // a key that is held, which begins to repeat after the time of a double click, and is pressed again when let go
    for key in [Key::Return, Key::space] {
        now += 60_000;
        begin();
        assert!(first().grab_focus());
        pump(&context, 200);
        hand.key(key, true, now);
        pump(&context, u64::from(DOUBLE) + 500);
        for at in 0..30 {
            hand.key(key, true, now + 2000 + at * 50);
            pump(&context, 50);
        }
        done(&|| hand.key(key, false, now + 3500));
        is(Some(key), "held", "BCD");
        press(Some(key), now + 3700);
        is(Some(key), "held, and once more", "BCD");
    }

    // one chooser at a time
    let add = buttons(&section, "Adicionar pasta…")[0].clone();
    add.grab_focus();
    add.emit_clicked();
    if add.is_sensitive() {
        wrong.push("the button that adds can be pressed with the chooser open".into());
    }
    let chooser = || {
        let all = gtk::Window::list_toplevels().into_iter();
        all.filter_map(|one| one.downcast::<gtk::Window>().ok())
            .find(|one| *one != window && one.is_visible())
    };
    wait(&context, 20, "the chooser opens", || chooser().is_some());
    chooser().unwrap().close();
    wait(&context, 20, "it can be pressed again", || add.is_sensitive());
    assert!(add.is_focus(), "and the keyboard is on it");

    // while the list is not known, nothing can be made of it: a file that is not understood, one with a list that is
    // not, and one that cannot be read
    let file = home.path().join("onda/config.toml");
    for unknown in [Some("this is not [toml"), Some("[library]\nfolders = 3\n"), None] {
        match unknown {
            Some(text) => fs::write(&file, text).unwrap(),
            None => {
                fs::remove_file(&file).unwrap();
                fs::create_dir(&file).unwrap();
            }
        }
        section.refresh();
        let on = [
            buttons(&section, "Retirar"),
            buttons(&section, "Adicionar pasta…"),
        ]
        .concat();
        assert_eq!(
            on.len(),
            2,
            "the one of the system, which is read, and the one that adds"
        );
        assert_eq!(
            on[0].tooltip_text().as_deref(),
            Some("Retirar “Músicas” da biblioteca")
        );
        if on.iter().any(|button| button.is_sensitive()) {
            wrong.push(format!("{unknown:?}: what would only fail can be pressed"));
        }
    }
    fs::remove_dir(&file).unwrap();
    begin();
    assert!(first().is_sensitive() && buttons(&section, "Adicionar pasta…")[0].is_sensitive());
    window.destroy();
    assert!(wrong.is_empty(), "{wrong:#?}");
}
