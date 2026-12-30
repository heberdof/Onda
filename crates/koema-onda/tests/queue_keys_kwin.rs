//! What the keyboard and the pointer do in the Fila, on a KWin of the test's own, with no screen: keys and clicks that
//! come from the outside, as those of a person. The Fila makes only the rows near the screen, and nothing here may tell.
//!
//! By hand, on a computer that has `kwin_wayland`:
//!
//! ```sh
//! cargo test --offline --locked -p koema-onda --test queue_keys_kwin -- --ignored --nocapture
//! ```

mod common;
mod kwin;
mod widgets;

use std::path::Path;

use common::*;
use gtk::{gio, graphene, prelude::*};
use gtk4 as gtk;
use koema_onda::{look::Look, player::Player, track::Track, ui::Ui};
use widgets::*;

const TAB: u32 = 15;
const SHIFT: u32 = 42;
const ENTER: u32 = 28;
const SPACE: u32 = 57;
const HOME: u32 = 102;
const UP: u32 = 103;
const PAGE_UP: u32 = 104;
const END: u32 = 107;
const DOWN: u32 = 108;
const PAGE_DOWN: u32 = 109;

/// The number that a row shows.
fn number(line: &gtk::Widget) -> Option<String> {
    let slot = line.first_child()?.downcast::<gtk::Stack>().ok()?;
    let number = slot.child_by_name("numero")?.downcast::<gtk::Label>().ok()?;
    Some(number.text().into())
}

fn lines(ui: &Ui) -> Vec<gtk::Widget> {
    let mut found = all_widgets(&ui.window);
    found.retain(|widget| widget.has_css_class("faixa") && widget.is_mapped());
    found
}

/// Where the keyboard is: the number of a row, or that it is out of the list.
fn focus(ui: &Ui) -> String {
    let at = gtk::prelude::GtkWindowExt::focus(&ui.window);
    let row = at
        .as_ref()
        .and_then(|at| at.first_child())
        .and_then(|line| number(&line));
    row.unwrap_or_else(|| "out".into())
}

fn scrolled(ui: &Ui) -> gtk::Adjustment {
    let list = lines(ui)[0].ancestor(gtk::ScrolledWindow::static_type()).unwrap();
    list.downcast::<gtk::ScrolledWindow>().unwrap().vadjustment()
}

/// Where the middle of the row with this number is, in the window.
fn place(ui: &Ui, wanted: &str) -> (i32, i32) {
    let line = lines(ui)
        .into_iter()
        .find(|line| number(line).as_deref() == Some(wanted))
        .unwrap();
    let middle = graphene::Point::new(line.width() as f32 / 2.0, line.height() as f32 / 2.0);
    let at = line.compute_point(&ui.window, &middle).unwrap();
    (at.x() as i32, at.y() as i32)
}

#[test]
#[ignore = "by hand: it needs kwin_wayland"]
fn the_keyboard_and_the_pointer_in_a_long_fila() {
    setup();
    let bus = Bus::start("kwin");
    let (_kwin, socket) = kwin::start(&bus);
    gtk::init().expect("GTK starts on the KWin of the test");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    ui.window.maximize();
    let dir = temp();
    let song = path_in(&dir, "a.wav");
    write_wav(&song, 44100, &vec![300; 44100 * 60]);
    let track = |at: usize| Track {
        title: format!("Faixa {at}"),
        artist: "Marina Calado".into(),
        album: "Maré Mansa".into(),
        duration: Some(60_000_000_000),
        read: true,
        ..Track::from_path(Path::new(&song))
    };
    player.append((1..=300).map(track).collect());
    pump(&context, 1500);
    let mut hand = kwin::Mouse::new(&socket);
    let pictures = pictures_dir();
    std::fs::create_dir_all(&pictures).unwrap();
    // what is told is where the keyboard is and which plays, unless it depends on the size of the text
    let tell = |what: &str, expected: Option<(&str, usize)>| {
        pump(&context, 400);
        let (keyboard, plays) = (focus(&ui), player.current().map_or(0, |at| at + 1));
        let place = scrolled(&ui).value();
        println!(
            "{what}: keyboard {keyboard}, plays {plays} {:?}, scrolled {place:.0}",
            player.state()
        );
        if let Some(expected) = expected {
            assert_eq!((&*keyboard, plays), expected, "{what}");
        }
        (keyboard.parse::<usize>().unwrap_or(0), place)
    };

    // at once, with the ring of the keyboard, and when the toolkit has hidden it: three seconds after the last key
    let picture = |name: &str| {
        shoot(&ui.window, &context, &pictures.join(format!("{name}-anel.png")));
        pump(&context, 4000);
        shoot(&ui.window, &context, &pictures.join(format!("{name}.png")));
    };

    // the way in, and out
    for turn in 0..20 {
        hand.key(TAB);
        pump(&context, 100);
        if focus(&ui) != "out" {
            tell(&format!("Tab {turn}"), Some(("1", 1)));
            break;
        }
    }
    assert_eq!(focus(&ui), "1", "Tab comes to the list");
    for (name, key, expected) in [
        ("Down", DOWN, ("2", 1)),
        ("Down", DOWN, ("3", 1)),
        ("Space", SPACE, ("3", 3)),
        ("Down", DOWN, ("4", 3)),
        ("Enter", ENTER, ("4", 4)),
    ] {
        hand.key(key);
        tell(name, Some(expected));
    }
    hand.key(PAGE_DOWN);
    let (page, _) = tell("Page Down", None);
    assert!(page > 5, "a page is more than a row");
    hand.key(PAGE_UP);
    tell("Page Up", None);
    for (name, key) in [("End", END), ("Down at the end", DOWN)] {
        hand.key(key);
        tell(name, Some(("300", 4)));
    }
    picture("mao-1-fim");
    hand.key_with(SHIFT, TAB);
    let (_, end) = tell("Shift+Tab", Some(("out", 4)));
    hand.key(TAB);
    assert_eq!(
        tell("Tab, back in", Some(("300", 4))).1,
        end,
        "the list stays where it was"
    );
    hand.key(HOME);
    tell("Home", Some(("1", 4)));
    hand.key(UP);
    tell("Up at the start", Some(("1", 4)));
    hand.key(TAB);
    assert_eq!(
        tell("Tab", Some(("out", 4))).1,
        0.0,
        "the list stays where it was"
    );
    hand.key(TAB);
    tell("Tab again", Some(("out", 4)));
    hand.key_with(SHIFT, TAB);
    pump(&context, 100);
    hand.key_with(SHIFT, TAB);
    tell("Shift+Tab, back in", Some(("1", 4)));
    hand.key(HOME);
    tell("Home again", Some(("1", 4)));

    // the pointer
    let (x, y) = place(&ui, "3");
    hand.go(x, y);
    hand.click(&context, 50);
    tell("One click on 3", Some(("3", 4)));
    pump(&context, 800);
    for _ in 0..2 {
        hand.click(&context, 30);
        pump(&context, 60);
    }
    tell("Two clicks on 3", Some(("3", 3)));
    picture("mao-2-ponteiro");

    // rows that change while the person is in the middle of the list
    for _ in 0..3 {
        hand.key(PAGE_DOWN);
        pump(&context, 200);
    }
    let middle = tell("Three pages down", None);
    assert!(middle.1 > 0.0);
    let id = |at: usize| player.tracks()[at].id;
    player.update(id(middle.0 - 1), |track| track.title = "Outro nome".into());
    assert_eq!(tell("The row with the keyboard changes", None), middle);
    player.update(id(0), |track| track.title = "Primeira".into());
    assert_eq!(tell("One out of sight changes", None), middle);
    player.append(vec![track(301)]);
    assert_eq!(tell("One more enters", None), middle);
    picture("mao-3-meio");
    hand.key(DOWN);
    assert_eq!(tell("Down, after all that", None).0, middle.0 + 1);
    player.clear();
    pump(&context, 600);
    player.append((1..=300).map(track).collect());
    assert_eq!(tell("Emptied, and filled again", Some(("out", 1))).1, 0.0);
}
