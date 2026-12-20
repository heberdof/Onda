//! Pictures of the settings page (the part "Som") and of the button of the exclusive mode with no device
//! chosen, in both looks, in the three languages, with devices invented for the picture: the list
//! with one chosen, with none listed, with a device the file names and the list lacks, and with a
//! choice that waits for the next start of the mode. Drawn to files by the toolkit's own renderer on a
//! private display; nothing is shown on any screen and no sound device is asked about.

mod common;
mod widgets;

use std::path::Path;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::Player,
    track::Track,
    ui::{Page, Ui},
};
use onda_exclusivo::{Capabilities, DeviceError, DeviceFormat, Kind, Listed, Output, Sample, Sink, Written};
use widgets::*;

/// A device that takes 16 and 24 bits up to 192 kHz and keeps nothing: for the picture of a device that
/// Onda has opened in the session, so that what it accepts is known.
struct Opened;

struct Takes(usize);

impl Output for Opened {
    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        Ok(Capabilities {
            samples: vec![Sample::S16, Sample::S24],
            rates: vec![44100, 48000, 96000, 192000],
            channels: vec![2],
            dsd: vec![],
        })
    }

    fn open(&mut self, format: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        Ok(Box::new(Takes(format.frame_bytes())))
    }
}

impl Sink for Takes {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        std::thread::sleep(std::time::Duration::from_millis(15));
        Ok(Written {
            frames: frames.len() / self.0,
            underrun: false,
        })
    }
    fn pause(&mut self, _: bool) -> Result<(), DeviceError> {
        Ok(())
    }
    fn drain(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
    fn discard(&mut self) {}
}

// names that name a card by its number, in the range of the private bus: nothing is looked up by them
const DAC: &str = "hw:4001,0";
const DESK: &str = "hw:4002,0";
const HEADPHONES: &str = "hw:4003,0";

fn invented() -> Vec<Listed> {
    vec![
        Listed {
            name: DAC.into(),
            label: "DAC USB de exemplo".into(),
            kind: Some(Kind::Usb),
        },
        Listed {
            name: DESK.into(),
            label: "Conversor de mesa de exemplo".into(),
            kind: Some(Kind::Usb),
        },
        Listed {
            name: HEADPHONES.into(),
            label: "Saída do fone da placa de exemplo".into(),
            kind: None,
        },
    ]
}

struct Scene {
    ui: Ui,
    player: Player,
    _home: tempfile::TempDir,
}

/// A window of `size`, with `listed` for the lister and `chosen` in the settings file; with `learn`,
/// the chosen device is first played on for a moment, so that Onda knows what it accepts.
fn scene(
    app: &gtk::Application,
    context: &glib::MainContext,
    dark: bool,
    listed: Vec<Listed>,
    chosen: Option<&str>,
    learn: bool,
    size: (i32, i32),
) -> Scene {
    let (sink, _) = sink();
    let player = Player::new(sink).unwrap();
    let home = temp();
    player.set_settings_home(home.path().to_path_buf());
    player.set_device_lister(move || listed.clone());
    player.set_output_factory(|_| Box::new(Opened));
    if let Some(name) = chosen {
        player.choose_device(name).unwrap();
    }
    let ui = Ui::new(app, &player, &Look::new(dark));
    ui.window.set_default_size(size.0, size.1);
    ui.window.present();
    pump(context, 500);
    if learn {
        let dir = temp();
        let path = path_in(&dir, "a.wav");
        write_wav(&path, 44100, &vec![300; 44100]);
        let mut track = Track::from_path(&path);
        koema_onda::probe::fill(&mut track, dir.path());
        player.append(vec![track]);
        player.set_exclusive(true);
        player.confirm_exclusive();
        player.play();
        wait(context, 20, "the device was opened", || {
            pump(context, 100);
            player.accepted_by(chosen.unwrap()).is_some()
        });
        player.set_exclusive(false);
        player.stop();
        player.clear();
        pump(context, 300);
    }
    Scene {
        ui,
        player,
        _home: home,
    }
}

fn compile_catalogues(into: &Path) {
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    for lang in ["en", "es"] {
        let dir = into.join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            std::process::Command::new("msgfmt")
                .arg("-o")
                .arg(dir.join("koema-onda.mo"))
                .arg(po.join(format!("{lang}.po")))
                .status()
                .unwrap()
                .success()
        );
    }
}

#[test]
fn the_settings_page_in_its_states_and_the_button_with_no_device() {
    setup();
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    let display = Broadway::start(91);
    display.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let locale = temp();
    compile_catalogues(locale.path());
    koema_onda::i18n::init(locale.path());
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let out = pictures_dir();
    std::fs::create_dir_all(&out).unwrap();
    let page = (1280, 900);

    // each picture: the page shown, then drawn, then the window goes
    let take = |name: &str, s: Scene| {
        s.ui.show(Page::Settings);
        // the side bar's marker moves with a short transition: let it finish
        pump(&context, 1500);
        shoot(&s.ui.window, &context, &out.join(name));
        s.ui.window.destroy();
        pump(&context, 200);
    };

    // the list with one chosen (and what the device accepts, which Onda learned by opening it), in both looks
    for (dark, name) in [(true, "dark"), (false, "light")] {
        let s = scene(&app, &context, dark, invented(), Some(DAC), true, page);
        assert!(!s.ui.settings.dop.is_active());
        take(&format!("settings-01-{name}.png"), s);
    }
    // the DoP switch on for the chosen device
    let s = scene(&app, &context, true, invented(), Some(DESK), false, page);
    s.ui.show(Page::Settings);
    pump(&context, 300);
    s.ui.settings.dop.set_active(true);
    pump(&context, 300);
    assert!(s.player.chosen_settings().dop);
    take("settings-02-dop-on.png", s);
    // no device listed, none chosen
    take(
        "settings-03-no-device-listed.png",
        scene(&app, &context, true, Vec::new(), None, false, page),
    );
    // a device the file names and the list lacks
    take(
        "settings-04-not-found-now.png",
        scene(&app, &context, true, invented(), Some("test_file"), false, page),
    );
    // a choice made while the exclusive mode is on waits for its next start
    let s = scene(&app, &context, true, invented(), Some(DAC), false, page);
    s.player.set_exclusive(true);
    s.ui.show(Page::Settings);
    pump(&context, 300);
    s.player.choose_device(DESK).unwrap();
    pump(&context, 300);
    assert!(s.player.choice_waits());
    take("settings-05-choice-waits.png", s);
    // the words in English and in Spanish
    for (lang, name) in [("en", "english"), ("es", "spanish")] {
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        take(
            &format!("settings-06-{name}.png"),
            scene(&app, &context, true, invented(), Some(DAC), true, page),
        );
    }
    unsafe { std::env::set_var("LANGUAGE", "pt_BR") };
    koema_onda::i18n::init(locale.path());

    // the exclusive mode asked for with no device chosen: it stays off and the page says what is missing
    let s = scene(&app, &context, true, invented(), None, false, (1280, 800));
    s.ui.show(koema_onda::ui::Page::Settings);
    choose_exclusive(&s.ui);
    pump(&context, 400);
    assert!(s.ui.settings.shared.is_active() && s.ui.settings.message.is_visible());
    shoot(
        &s.ui.window,
        &context,
        &out.join("settings-07-exclusive-with-no-device.png"),
    );
    s.ui.window.destroy();
    pump(&context, 200);
}
