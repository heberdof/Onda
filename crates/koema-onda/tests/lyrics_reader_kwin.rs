//! What reaches a screen reader, and the eye, while the lines of a song pass: on a real accessibility bus, a private one,
//! and on a KWin of the test's own, with no screen, which draws at its own pace as a real one does.
//!
//! By hand, on a computer that has `kwin_wayland` and `at-spi2-registryd`:
//!
//! ```sh
//! cargo test --offline --locked -p koema-onda --test lyrics_reader_kwin -- --ignored --nocapture
//! ```

mod common;
mod kwin;
mod widgets;

use std::{cell::RefCell, rc::Rc, time::Duration};

use common::{die_with_parent::SpawnTied, *};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::{Player, State},
    ui::{Page, Ui},
};
use widgets::*;

#[test]
#[ignore = "by hand: it needs kwin_wayland and at-spi2-registryd"]
fn the_lines_that_pass_are_not_announced_and_the_list_slides() {
    setup();
    let bus = Bus::start("kwin");
    let (_kwin, _socket) = kwin::start(&bus);
    let _registry = kwin::Kwin(
        std::process::Command::new("/usr/lib/at-spi2-registryd")
            .env_clear()
            .envs(barrier_env())
            .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
            .env("AT_SPI_BUS_ADDRESS", &bus.address)
            .spawn_tied()
            .expect("the registry of accessible programs starts"),
    );
    // SAFETY: before GTK starts
    unsafe {
        std::env::set_var("AT_SPI_BUS_ADDRESS", &bus.address);
        std::env::set_var("GTK_A11Y", "atspi");
    }
    std::thread::sleep(Duration::from_millis(500));
    gtk::init().expect("GTK starts on the KWin of the test");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    let dir = temp();
    let song = path_in(&dir, "cantada.wav");
    write_wav(&song, 44100, &vec![300; 44100 * 40]);
    let lines: String = (1..=39)
        .map(|at| format!("[00:{at:02}.00]Linha {at}\n"))
        .collect();
    std::fs::write(song.with_extension("lrc"), lines).unwrap();
    ui.open_paths(&[song], false);
    wait_opened(&ui);
    ui.show(Page::Agora);
    pump(&context, 1500);

    // all that the program tells the bus of what is on the screen
    let reader = gio::DBusConnection::for_address_sync(
        &bus.address,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
    )
    .unwrap();
    // a program tells only what somebody asked the registry for, as a screen reader does
    let asks = ("object:", Vec::<String>::new(), "").to_variant();
    reader
        .call_sync(
            Some("org.a11y.atspi.Registry"),
            "/org/a11y/atspi/registry",
            "org.a11y.atspi.Registry",
            "RegisterEvent",
            Some(&asks),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
        )
        .unwrap();
    let told: Rc<RefCell<Vec<String>>> = Rc::default();
    let tell = told.clone();
    let _listening = reader.subscribe_to_signal(
        None,
        Some("org.a11y.atspi.Event.Object"),
        None,
        None,
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            tell.borrow_mut().push(format!(
                "{} {} {}",
                signal.signal_name, signal.object_path, signal.parameters
            ));
        },
    );
    player.play();
    wait(&context, 10, "it plays", || player.state() == State::Playing);
    let list = all_widgets(&ui.window)
        .into_iter()
        .find_map(|widget| {
            widget
                .downcast::<gtk::ListBox>()
                .ok()
                .filter(|list| list.has_css_class("letra"))
        })
        .unwrap();
    let sung = || {
        let rows = (0..39).filter_map(|at| list.row_at_index(at));
        rows.filter(|row| row.has_css_class("letra-atual"))
            .map(|row| row.index())
            .next()
    };
    // GTK tells of a line only after the reader was there, and nothing of the first one: go by those about to pass
    for at in 12..24 {
        told.borrow_mut().clear();
        assert!(list.row_at_index(at).unwrap().grab_focus());
        pump(&context, 200);
        assert!(
            at == 12 || told.borrow().iter().any(|told| told.contains("focused")),
            "{at}"
        );
    }
    ui.bar.play.grab_focus();
    pump(&context, 1500);
    player.seek(15_100_000_000);
    pump(&context, 1000);
    told.borrow_mut().clear();
    let before = sung().unwrap();
    pump(&context, 5000);
    let passed = sung().unwrap() - before;
    assert!((4..=6).contains(&passed), "{passed} lines passed");
    // the bar tells its place, and the line sung, drawn larger, where it and the others are: neither is words
    let of_the_lines: Vec<String> = told
        .borrow()
        .iter()
        .filter(|told| !told.contains("accessible-value") && !told.starts_with("BoundsChanged"))
        .cloned()
        .collect();
    println!("{passed} lines passed; told meanwhile: {of_the_lines:#?}");
    assert_eq!(of_the_lines, [""; 0], "no line that passes is announced");
    // and the bus does work: the line that the keyboard goes to is told
    assert!(list.row_at_index(2).unwrap().grab_focus());
    pump(&context, 1000);
    println!(
        "active {}; told of the focus: {:#?}",
        ui.window.is_active(),
        told.borrow()
    );
    assert!(told.borrow().iter().any(|told| told.contains("focused")));
    ui.bar.play.grab_focus();
    pump(&context, 4500);

    // how long the window waits for the most words that are shown
    let line = |at| {
        format!(
            "[{:02}:{:02}]Linha {at}, e mais algumas palavras\n",
            at / 60,
            at % 60
        )
    };
    let many: String = (0..2000).map(line).collect();
    let all: Vec<_> = [
        ("two lines", "Um\nDois\n".into()),
        ("the most lines", many),
        ("one line", "letra ".repeat(16_000)),
    ]
    .into_iter()
    .map(|(what, words)| {
        let song = path_in(&dir, &format!("{what}.wav"));
        write_wav(&song, 44100, &[300; 44100]);
        std::fs::write(song.with_extension("lrc"), words).unwrap();
        (what, song)
    })
    .collect();
    let (again, _) = (player.tracks(), player.stop());
    for (what, song) in all {
        ui.show(Page::Fila);
        player.clear();
        ui.open_paths(&[song], false);
        wait_opened(&ui);
        pump(&context, 1000);
        let mut turns = Vec::new();
        let began = std::time::Instant::now();
        ui.show(Page::Agora);
        while began.elapsed() < Duration::from_secs(3) {
            let turn = std::time::Instant::now();
            context.iteration(false);
            turns.push(turn.elapsed());
        }
        turns.sort();
        println!(
            "{what}: the longest turns of the window took {:?}",
            &turns[turns.len() - 5..]
        );
    }
    player.clear();
    ui.open_paths(&[again[0].path.clone()], false);
    wait_opened(&ui);
    ui.show(Page::Agora);
    player.play();
    wait(&context, 10, "it plays again", || {
        player.state() == State::Playing
    });
    pump(&context, 1000);
    ui.bar.play.grab_focus();
    pump(&context, 4500);

    // the list slides from one line to a far one
    player.pause();
    pump(&context, 500);
    let around = list.ancestor(gtk::ScrolledWindow::static_type()).unwrap();
    let scroll = around.downcast::<gtk::ScrolledWindow>().unwrap().vadjustment();
    let places: Rc<RefCell<Vec<f64>>> = Rc::default();
    let seen = places.clone();
    scroll.connect_value_changed(move |scroll| seen.borrow_mut().push(scroll.value()));
    player.seek(35_100_000_000);
    pump(&context, 1000);
    println!("slid by {:?}", places.borrow());
    assert!(
        places.borrow().len() > 5 && places.borrow().is_sorted(),
        "it slides, with no way back"
    );
    let settings = gtk::Settings::default().unwrap();
    settings.set_gtk_enable_animations(false);
    places.borrow_mut().clear();
    player.seek(10_100_000_000);
    pump(&context, 1000);
    println!("with no animations: {:?}", places.borrow());
    assert_eq!(places.borrow().len(), 1);
    player.stop();
}
