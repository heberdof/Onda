//! The program: one instance (a second `koema-onda file` plays in the window that is open), the
//! window, the player on the system's mix, and the look that follows the desktop.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gstreamer as gst;
use gtk::prelude::*;
use gtk4 as gtk;

use crate::{
    config::{Playback, Settings},
    device_bus, folders, i18n,
    mpris::{self, Hooks},
    player::Player,
    ui::{APP_ID, Ui, current_look},
};

pub fn run() -> glib::ExitCode {
    if std::env::args().any(|arg| arg == "--version") {
        println!("koema-onda {}", env!("CARGO_PKG_VERSION"));
        println!("SQLite {}", rusqlite::version());
        return glib::ExitCode::SUCCESS;
    }
    i18n::init(&i18n::locale_dir());
    if let Err(error) = onda_exclusivo::init()
        .map_err(|e| e.to_string())
        .and_then(|()| audio_sink().map(|_| ()))
    {
        eprintln!("{error}");
        return glib::ExitCode::FAILURE;
    }
    let app = gtk::Application::builder()
        .application_id(APP_ID)
        .flags(gtk::gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    let ui: Rc<RefCell<Option<Ui>>> = Rc::default();
    let ensure = {
        let ui = ui.clone();
        move |app: &gtk::Application| -> Ui {
            if let Some(ui) = ui.borrow().as_ref() {
                return ui.clone();
            }
            let built = build(app);
            *ui.borrow_mut() = Some(built.clone());
            built
        }
    };
    let on_activate = ensure.clone();
    app.connect_activate(move |app| on_activate(app).present());
    app.connect_open(move |app, files, _| {
        let ui = ensure(app);
        let paths: Vec<PathBuf> = files.iter().filter_map(|file| file.path()).collect();
        ui.open_paths(&paths, true);
        ui.present();
    });
    app.run()
}

/// Where the sound goes: the system's own sink, the mix of every program.
/// `ONDA_AUDIO_SINK` names another element, and exists only for tests of the whole program (feature
/// `test-hooks`, which a release build refuses); an element that cannot be made is an error, never a fall
/// back to the system's sink.
fn audio_sink() -> Result<gst::Element, String> {
    #[cfg(feature = "test-hooks")]
    let name = match std::env::var("ONDA_AUDIO_SINK") {
        Ok(name) if !name.is_empty() => name,
        _ => "autoaudiosink".to_owned(),
    };
    #[cfg(not(feature = "test-hooks"))]
    let name = "autoaudiosink".to_owned();
    gst::ElementFactory::make(&name)
        .build()
        .map_err(|error| format!("koema-onda: the audio sink {name} cannot be made: {error}"))
}

fn build(app: &gtk::Application) -> Ui {
    onda_exclusivo::init().expect("GStreamer starts");
    let sink = audio_sink().expect("the sink was checked when the program started");
    let player = Player::new(sink).expect("the player starts");
    // the device of the exclusive mode is the one the person wrote in Onda's file, and no other. With no
    // device named there is none: the button stays off and no device is ever built, never the default one.
    let settings = Settings::read(&glib::user_config_dir());
    player.configure_exclusive(settings, app.dbus_connection());
    // the repeat and the shuffle come back as the person left them (set before the folder is known, so
    // that reading them writes nothing)
    let playback = Playback::read(&glib::user_config_dir());
    player.set_repeat(playback.repeat);
    player.set_shuffle(playback.shuffle);
    player.set_settings_home(glib::user_config_dir());
    // the list of devices is asked of the sound library only when the person opens the settings page
    player.set_device_lister(onda_exclusivo::list_playback_devices);
    // the volume control of the device is looked for, in the card's mixer, only once the volume warning was answered
    player.set_volume_finder(onda_exclusivo::mixer::find);
    let ui = Ui::new(app, &player, &current_look());
    // asked for before the library, whose first reading may hold the file for long
    let keeper = ui.keep_fila(&glib::user_data_dir());
    ui.biblioteca.set_settings_home(&glib::user_config_dir());
    ui.biblioteca
        .follow(glib::user_special_dir(glib::UserDirectory::Music), || {
            folders::follow(
                &glib::user_data_dir(),
                &glib::home_dir(),
                &glib::user_config_dir(),
            )
        });
    let biblioteca = ui.biblioteca.clone();
    app.connect_shutdown(move |_| {
        keeper.close();
        biblioteca.close();
    });
    // only for the tests of the whole program (feature `test-hooks`): what a person would click, clicked
    // at the start
    #[cfg(feature = "test-hooks")]
    if std::env::var_os("ONDA_TEST_CLICK_EXCLUSIVE").is_some() && player.exclusive_available() {
        ui.click_through_for_tests();
    }
    // on the session bus: a desktop's media widget and the media keys talk to the program here
    if let Some(connection) = app.dbus_connection() {
        let (raise, quit, open) = (ui.clone(), app.clone(), ui.clone());
        let hooks = Hooks {
            raise: Box::new(move || raise.present()),
            quit: Box::new(move || quit.quit()),
            open: Box::new(move |path| open.open_paths(&[path], true)),
        };
        // what the system is told of the device Onda holds, and the steps of its volume it may ask
        match device_bus::Service::start(&connection, &player) {
            Ok(service) => std::mem::forget(service),
            Err(error) => eprintln!("koema-onda: the device on the bus: {error}"),
        }
        match mpris::Service::start(&connection, &player, hooks) {
            // it lives as long as the program does
            Ok(service) => std::mem::forget(service),
            Err(error) => eprintln!("koema-onda: MPRIS: {error}"),
        }
    }
    ui
}
