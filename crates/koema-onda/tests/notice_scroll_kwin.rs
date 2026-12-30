//! A message of the Fila longer than eight lines, with real keys and a real accessibility bus: Tab stops at it, the keys
//! scroll it to its last line and go on to the X, and what a screen reader asks for has all of its lines. On a KWin of
//! the test's own, with no screen, and on a private bus.
//!
//! By hand, on a computer that has `kwin_wayland` and `at-spi2-registryd`:
//!
//! ```sh
//! cargo test --offline --locked -p koema-onda --test notice_scroll_kwin -- --ignored --nocapture
//! ```

mod common;
mod kwin;
mod widgets;

use common::{die_with_parent::SpawnTied, *};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use koema_onda::{look::Look, ui::Ui};
use widgets::*;

/// Keys by their numbers in Linux.
const TAB: u32 = 15;
const SHIFT: u32 = 42;
const HOME: u32 = 102;
const UP: u32 = 103;
const DOWN: u32 = 108;
const CAPS_LOCK: u32 = 58;
const END: u32 = 107;
const PAGE_DOWN: u32 = 109;
const ENTER: u32 = 28;

/// Asks as a screen reader does. The window answers in the same thread, so its turns go on meanwhile.
fn ask(
    bus: &gio::DBusConnection,
    (name, path): (&str, &str),
    method: (&str, &str),
    with: Option<glib::Variant>,
) -> Option<glib::Variant> {
    let (tell, told) = std::sync::mpsc::channel();
    bus.call(
        Some(name),
        path,
        method.0,
        method.1,
        with.as_ref(),
        None,
        gio::DBusCallFlags::NONE,
        2000,
        gio::Cancellable::NONE,
        move |answer| {
            let _ = tell.send(answer.ok());
        },
    );
    let context = glib::MainContext::default();
    loop {
        if let Ok(answer) = told.try_recv() {
            return answer;
        }
        context.iteration(true);
    }
}

/// The role, the name and the text of all there is below `at`.
fn read(bus: &gio::DBusConnection, at: (&str, &str), found: &mut Vec<(String, String, String, bool)>) {
    const IT: &str = "org.a11y.atspi.Accessible";
    let first = |answer: Option<glib::Variant>| answer.map(|answer| answer.child_value(0));
    let role = first(ask(bus, at, (IT, "GetRoleName"), None));
    let name = ("org.freedesktop.DBus.Properties", "Get");
    let name = first(ask(bus, at, name, Some((IT, "Name").to_variant())));
    let text = ("org.a11y.atspi.Text", "GetText");
    let text = first(ask(bus, at, text, Some((0i32, -1i32).to_variant())));
    // the state "focused" is the twelfth bit
    let states = first(ask(bus, at, (IT, "GetState"), None));
    let focused =
        states.is_some_and(|states| states.child_value(0).get::<u32>().unwrap_or(0) & (1 << 12) != 0);
    let word = |value: Option<glib::Variant>| {
        let value = value.map(|value| {
            if value.type_() == "v" {
                value.child_value(0)
            } else {
                value
            }
        });
        value.and_then(|value| value.get::<String>()).unwrap_or_default()
    };
    found.push((word(role), word(name), word(text), focused));
    let children = first(ask(bus, at, (IT, "GetChildren"), None));
    for child in children.iter().flat_map(|children| children.iter()) {
        let name = child.child_value(0).get::<String>().unwrap();
        let path = child.child_value(1).str().unwrap().to_owned();
        read(bus, (&name, &path), found);
    }
}

#[test]
#[ignore = "by hand: it needs kwin_wayland and at-spi2-registryd"]
fn real_keys_and_a_screen_reader_reach_all_of_a_long_message() {
    setup();
    let bus = Bus::start("kwin");
    let (_kwin, socket) = kwin::start(&bus);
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
    std::thread::sleep(std::time::Duration::from_millis(500));
    gtk::init().expect("GTK starts on the KWin of the test");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let mut look = Look::new(true);
    look.text_scale = 1.5;
    let ui = Ui::new(&app, &player_with_songs(5), &look);
    ui.bar.freeze();
    ui.window.set_default_size(1000, 700);
    ui.window.present();
    let mut all: Vec<_> = (1..=12).map(|at| format!("{at:02}.wav (não existe)")).collect();
    // one with nowhere to break it
    all[4] = "MW".repeat(200);
    let all = all.join("\n");
    ui.fila.say_left_out(&all);
    pump(&context, 1000);
    let text = all_widgets(&ui.window)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
        .find(|label| label.is_mapped() && label.text() == all)
        .unwrap();
    let scroll = text
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap();
    println!(
        "the window is {} high, the message {}",
        ui.window.height(),
        scroll.height()
    );
    let adjustment = scroll.vadjustment();
    let mut keys = kwin::Mouse::new(&socket);
    let mut press = |key| {
        keys.key(key);
        pump(&context, 600);
    };
    let focus = || gtk::prelude::GtkWindowExt::focus(&ui.window);

    ui.fila.clear.grab_focus();
    pump(&context, 200);
    press(TAB);
    assert_eq!(focus(), Some(scroll.clone().upcast()), "Tab stops at the message");

    let reader = gio::DBusConnection::for_address_sync(
        &bus.address,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
    )
    .unwrap();
    let mut found = Vec::new();
    let registry = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root");
    read(&reader, registry, &mut found);
    println!("{} things read", found.len());
    for (role, name, text, focused) in found.iter().filter(|one| one.1 == all || one.2 == all) {
        println!("{role}, focused {focused}: name {name:?}, text {text:?}");
    }
    assert!(
        found.iter().any(|(_, name, _, focused)| *focused && *name == all),
        "at the stop of the keyboard, the whole message"
    );
    assert!(
        found.iter().any(|(_, _, text, _)| *text == all),
        "and it can be read line by line"
    );

    let end = adjustment.upper() - adjustment.page_size();
    assert!(end > 0.0);
    assert!(!text.layout().is_ellipsized(), "nothing is cut");
    assert!(adjustment.upper() >= f64::from(text.layout().pixel_size().1));
    press(DOWN);
    let down = adjustment.value();
    assert!(down > 0.0, "the arrow scrolls");
    press(UP);
    assert_eq!(adjustment.value(), 0.0);
    press(PAGE_DOWN);
    assert!(adjustment.value() > down);
    press(HOME);
    assert_eq!(adjustment.value(), 0.0);
    press(END);
    assert!(
        (adjustment.value() - end).abs() < 1.0,
        "the last line is in sight"
    );
    // a line that comes or goes below leaves the person where they are reading; a new opening begins at its top
    let read = adjustment.value() - 30.0;
    adjustment.set_value(read);
    for waiting in [true, false] {
        ui.fila.show_waiting(waiting);
        pump(&context, 600);
        assert_eq!(adjustment.value(), read, "waiting {waiting}");
    }
    ui.fila.say("Não toca: Ciranda");
    pump(&context, 600);
    assert_eq!(adjustment.value(), read, "a song that does not play");
    ui.fila.say_left_out(&all);
    pump(&context, 600);
    assert_eq!(adjustment.value(), 0.0, "a new opening");
    // what comes late goes below, and the person stays where they are reading; Caps Lock does not stop the arrows
    adjustment.set_value(read);
    ui.fila.say_left_out_too("tarde.wav (não existe)");
    pump(&context, 600);
    assert_eq!(adjustment.value(), read, "a late opening");
    press(CAPS_LOCK);
    press(UP);
    assert!(adjustment.value() < read, "the arrows with Caps Lock");
    press(CAPS_LOCK);
    ui.fila.say_left_out(&all);
    pump(&context, 600);
    assert_eq!(focus(), Some(scroll.clone().upcast()));
    // said again, shorter, it is as high as its words and does not scroll; and long again it begins at its beginning
    let high = scroll.height();
    ui.fila.say_left_out("01.wav (não existe)");
    pump(&context, 600);
    assert!(
        scroll.height() < high / 4 && !scroll.can_focus(),
        "{} high",
        scroll.height()
    );
    let tip = || focus().and_then(|widget| widget.tooltip_text());
    assert_eq!(
        tip().as_deref(),
        Some("Fechar a mensagem"),
        "the keyboard is not lost with the stop it was at"
    );
    ui.fila.say_left_out(&all);
    pump(&context, 600);
    assert_eq!((scroll.height(), adjustment.value()), (high, 0.0));
    ui.fila.clear.grab_focus();
    press(TAB);
    press(TAB);
    assert_eq!(
        tip().as_deref(),
        Some("Fechar a mensagem"),
        "and the X comes next"
    );
    // and back, out of the message
    let mut back = || {
        keys.key_with(SHIFT, TAB);
        pump(&context, 600);
    };
    back();
    assert_eq!(
        focus(),
        Some(scroll.clone().upcast()),
        "Shift+Tab goes back to the words"
    );
    back();
    assert_eq!(focus(), Some(ui.fila.clear.clone().upcast()), "and out of them");
    let mut press = |key| {
        keys.key(key);
        pump(&context, 600);
    };
    press(TAB);
    press(TAB);
    assert_eq!(tip().as_deref(), Some("Fechar a mensagem"));
    press(ENTER);
    assert!(!text.is_mapped(), "it closes the message");
    assert!(focus().is_some(), "and the keyboard is somewhere");
}
