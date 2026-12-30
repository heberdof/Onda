//! The keyboard and the pointer in the page "Biblioteca", with keys and clicks that come from a KWin of the test's own,
//! with no screen.
//!
//! By hand, on a computer that has `kwin_wayland`:
//!
//! ```sh
//! cargo test --offline --locked -p koema-onda --test library_keys_kwin -- --ignored --nocapture
//! ```

mod common;
mod kwin;
mod widgets;

use common::*;
use gtk::{gio, graphene, prelude::*};
use gtk4 as gtk;
use koema_onda::{
    indexer::Report,
    library::{Kept, Problem, Song},
    look::Look,
    player::{Player, State},
    ui::{Page, Ui},
};
use widgets::*;

// the keys, as the kernel numbers them
const ESCAPE: u32 = 1;
const TAB: u32 = 15;
const ENTER: u32 = 28;
const CONTROL: u32 = 29;
const SHIFT: u32 = 42;
const SPACE: u32 = 57;
const F10: u32 = 68;
const DOWN: u32 = 108;
const MENU: u32 = 127;

fn title(line: &gtk::Widget) -> Option<String> {
    let mut parts = Vec::new();
    walk(line, &mut parts);
    let title = parts.iter().find(|part| part.has_css_class("faixa-titulo"))?;
    Some(title.downcast_ref::<gtk::Label>()?.text().into())
}

#[test]
#[ignore = "by hand: it needs kwin_wayland"]
fn everything_in_the_library_is_done_with_the_keyboard_and_with_the_pointer() {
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
    let tone = path_in(&dir, "a.wav");
    write_wav(&tone, 44100, &vec![300; 44100 * 60]);
    let song = |at: usize| Kept {
        id: (at as i64, 0),
        added: 0,
        song: Song {
            sound: tone.clone(),
            title: format!("Faixa {at}"),
            away: at == 3,
            ..Song::default()
        },
    };
    ui.show(Page::Biblioteca);
    ui.biblioteca.show((1..=9).map(song).collect());
    pump(&context, 1500);
    let list = list_of(&ui.window, true);
    let mut hand = kwin::Mouse::new(&socket);
    let menu = all_widgets(
        list.upcast_ref::<gtk::Widget>()
            .root()
            .unwrap()
            .downcast_ref()
            .unwrap(),
    )
    .into_iter()
    .filter(|widget| widget.is_ancestor(&list))
    .find_map(|widget| widget.downcast::<gtk::PopoverMenu>().ok())
    .expect("the menu of a row");
    let on = || {
        let row = list
            .focus_child()
            .filter(|_| list.is_focus() || list.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN));
        row.and_then(|row| title(&row.first_child()?))
    };
    let fila = || player.tracks().len();
    let plays = || player.current_track().map(|track| track.title);
    let settled = |what: &str| {
        pump(&context, 500);
        println!(
            "{what}: keyboard {:?}, plays {:?} of {}, says {:?}",
            on(),
            plays(),
            fila(),
            ui.biblioteca.said()
        );
    };

    for _ in 0..20 {
        hand.key(TAB);
        pump(&context, 100);
        if on().is_some() {
            break;
        }
    }
    settled("Tab");
    assert_eq!(on().as_deref(), Some("Faixa 1"));
    hand.key(DOWN);
    hand.key_with(CONTROL, ENTER);
    settled("Ctrl+Enter on 2");
    assert_eq!((fila(), player.state()), (1, State::Stopped));
    assert_eq!(
        ui.biblioteca.said().as_deref(),
        Some("Faixa 2 entrou no fim da Fila.")
    );
    hand.key(DOWN);
    for key in [ENTER, SPACE, MENU] {
        hand.key(key);
    }
    hand.key_with(CONTROL, ENTER);
    settled("everything on 3, out of reach");
    assert_eq!(
        (fila(), player.state(), menu.is_visible()),
        (1, State::Stopped, false)
    );
    hand.key(DOWN);
    hand.key(ENTER);
    settled("Enter on 4");
    assert_eq!((fila(), plays().as_deref()), (8, Some("Faixa 4")));
    hand.key(DOWN);
    hand.key(SPACE);
    settled("Space on 5");
    assert_eq!((fila(), plays().as_deref()), (8, Some("Faixa 5")));
    // the menu, by its key and by the other one: the first choice plays, the second adds
    hand.key(DOWN);
    hand.key(MENU);
    settled("Menu on 6");
    assert!(menu.is_visible());
    hand.key(ENTER);
    settled("Enter in the menu");
    assert_eq!(
        (fila(), plays().as_deref(), menu.is_visible()),
        (8, Some("Faixa 6"), false)
    );
    assert_eq!(
        on().as_deref(),
        Some("Faixa 6"),
        "the keyboard is back on the row"
    );
    hand.key_with(SHIFT, F10);
    pump(&context, 500);
    hand.key(DOWN);
    hand.key(ENTER);
    settled("Shift+F10, Down, Enter");
    assert_eq!((fila(), plays().as_deref()), (9, Some("Faixa 6")));
    hand.key(MENU);
    pump(&context, 500);
    hand.key(ESCAPE);
    settled("Menu, Escape");
    assert_eq!((fila(), menu.is_visible()), (9, false));

    // the pointer
    let go = |hand: &mut kwin::Mouse, called: &str| {
        let line = lines_in(&list)
            .into_iter()
            .find(|line| title(line).as_deref() == Some(called))
            .unwrap();
        let middle = graphene::Point::new(line.width() as f32 / 2.0, line.height() as f32 / 2.0);
        let at = line.compute_point(&ui.window, &middle).unwrap();
        hand.go(at.x() as i32, at.y() as i32);
    };
    go(&mut hand, "Faixa 7");
    hand.click(&context, 50);
    settled("one click on 7");
    assert_eq!(plays().as_deref(), Some("Faixa 6"));
    pump(&context, 800);
    for _ in 0..2 {
        hand.click(&context, 30);
        pump(&context, 60);
    }
    settled("two clicks on 7");
    assert_eq!((fila(), plays().as_deref()), (8, Some("Faixa 7")));
    go(&mut hand, "Faixa 8");
    hand.second_click(&context);
    settled("the other button on 8");
    assert!(menu.is_visible());
    let pictures = pictures_dir();
    std::fs::create_dir_all(&pictures).unwrap();
    shoot(&ui.window, &context, &pictures.join("mao-menu.png"));
    hand.key(ENTER);
    settled("Enter in the menu");
    assert_eq!(plays().as_deref(), Some("Faixa 8"));
    go(&mut hand, "Faixa 3");
    hand.second_click(&context);
    settled("the other button on 3, out of reach");
    assert!(!menu.is_visible());

    // the buttons of the messages take the keyboard to the list, and leave it where the person scrolled it: it goes
    // less than a row away, as it is higher without the message
    ui.biblioteca.show((1..=2000).map(song).collect());
    pump(&context, 500);
    let place = card_of(&list).vadjustment();
    let stopped = || {
        ui.biblioteca.tell(Report {
            problem: Some(Problem::Folder(std::io::Error::other("full"))),
            ..Report::default()
        })
    };
    let swapped = || list.emit_by_name::<()>("activate", &[&8u32]);
    let press = |hand: &mut kwin::Mouse, called: &str, pointer: bool| {
        list.scroll_to(0, gtk::ListScrollFlags::FOCUS, None);
        pump(&context, 300);
        place.set_value(20_000.0);
        pump(&context, 500);
        let button = all_widgets(&ui.window)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.is_mapped() && button.label().as_deref() == Some(called))
            .unwrap_or_else(|| panic!("{called} is on the screen"));
        let before = place.value();
        if pointer {
            let middle = graphene::Point::new(button.width() as f32 / 2.0, button.height() as f32 / 2.0);
            let at = button.compute_point(&ui.window, &middle).unwrap();
            hand.go(at.x() as i32, at.y() as i32);
            hand.click(&context, 50);
        } else {
            assert!(button.grab_focus());
            hand.key(ENTER);
        }
        settled(&format!("{called}, by the pointer: {pointer}"));
        assert!(!button.is_mapped(), "it was pressed");
        println!("{before} {}", place.value());
        place.value() - before
    };
    for called in ["Tentar de novo", "Desfazer"] {
        let come = || {
            if called == "Desfazer" {
                swapped()
            } else {
                stopped()
            }
        };
        for pointer in [false, true] {
            come();
            let moved = press(&mut hand, called, pointer);
            assert!(on().is_some(), "{called}: the keyboard is in the list");
            assert!(moved.abs() < 68.0, "{called}: the list went {moved} away");
        }
    }
}
