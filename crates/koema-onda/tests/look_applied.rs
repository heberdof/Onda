//! The look is applied a few times after a change and then no more: a change of the settings folder,
//! and a change of the desktop's light and dark, each followed by a quiet time in which nothing is
//! applied again.

mod common;
mod widgets;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::ui::{Ui, current_look};
use widgets::*;

#[test]
fn one_change_is_applied_a_few_times_and_then_it_stops() {
    setup();
    let broadway = Broadway::start(75);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let koema = glib::user_config_dir().join("koema");
    std::fs::create_dir_all(&koema).unwrap();
    let ui = Ui::new(&app, &player_with_songs(2), &current_look());
    ui.window.present();
    pump(&context, 700);

    // one turn of the loop at a time, so that a look that is applied without end shows as a count and
    // not as a test that never comes back
    let spin = |milliseconds: u64| {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(milliseconds);
        while std::time::Instant::now() < end {
            context.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    // after a change, count what was applied while it settles, then again after a quiet time
    let settle = |what: &str| {
        // a look applied without end holds the main loop in one turn and never lets it come back: the
        // watchdog ends the test, naming what was going on
        let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watch = finished.clone();
        let named = what.to_owned();
        std::thread::spawn(move || {
            for _ in 0..150 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if watch.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
            }
            eprintln!("FAILED: {named}: the main loop never came back, the look is applied without end");
            std::process::exit(1);
        });
        let before = ui.looks_applied();
        spin(1500);
        let first = ui.looks_applied();
        spin(1500);
        let second = ui.looks_applied();
        assert!(
            first - before <= 6,
            "{what}: {} applications for one change",
            first - before
        );
        assert_eq!(
            first, second,
            "{what}: the look goes on being applied with nothing changing"
        );
        finished.store(true, std::sync::atomic::Ordering::SeqCst);
    };
    settle("at rest");

    std::fs::write(koema.join("shell.toml"), "theme = \"Koema Claro\"\n").unwrap();
    settle("the settings folder changed to light");
    assert!(ui.window.has_css_class("claro"));
    std::fs::write(koema.join("shell.toml"), "theme = \"Koema Escuro\"\n").unwrap();
    settle("the settings folder changed to dark");

    std::fs::remove_file(koema.join("shell.toml")).unwrap();
    spin(500);
    let settings = gtk::Settings::default().unwrap();
    settings.set_gtk_interface_color_scheme(gtk::InterfaceColorScheme::Light);
    settle("the desktop went light");
    assert!(ui.window.has_css_class("claro"));
    settings.set_gtk_interface_color_scheme(gtk::InterfaceColorScheme::Dark);
    settle("the desktop went dark");
    assert!(ui.window.has_css_class("escuro"));
    ui.window.destroy();
}
