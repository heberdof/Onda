//! The slider of the bar in the exclusive mode, on a private display: the device's own volume when
//! the device has a control, greyed out with the reason when it has none, the shared volume back
//! after the mode. Also drawn to PNG files, in both themes. A device and a control of the test's own.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private
//! folder, which is removed at the end.

mod common;
mod widgets;

use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    config::Settings,
    look::Look,
    player::{Button, Player},
    track::Track,
    ui::Ui,
};
use onda_exclusivo::{
    Capabilities, DeviceError, DeviceFormat, Output, Sample, Sink, Written,
    mixer::{Control, MixerError, Volume},
};
use widgets::{pictures_dir, shoot};

#[derive(Clone, Default)]
struct Device(Arc<Mutex<Vec<u8>>>);
struct Writes(Device);

impl Output for Device {
    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        Ok(Capabilities {
            samples: vec![Sample::S16],
            rates: vec![44100],
            channels: vec![2],
            dsd: vec![],
        })
    }
    fn open(&mut self, _: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        Ok(Box::new(Writes(self.clone())))
    }
}

impl Sink for Writes {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        std::thread::sleep(Duration::from_millis(20));
        (self.0).0.lock().unwrap().extend_from_slice(frames);
        Ok(Written {
            frames: frames.len() / 4,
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

/// A control that is a number in a cell, with every write it was given.
#[derive(Clone, Default)]
struct Mixer {
    now: Rc<Cell<i64>>,
    writes: Rc<RefCell<Vec<i64>>>,
}

struct Invented(Mixer);

impl Control for Invented {
    fn range(&self) -> (i64, i64) {
        (0, 64)
    }
    fn get(&mut self) -> Result<i64, MixerError> {
        Ok(self.0.now.get())
    }
    fn set(&mut self, raw: i64) -> Result<(), MixerError> {
        self.0.writes.borrow_mut().push(raw);
        self.0.now.set(raw);
        Ok(())
    }
}

/// A player with the device named, a song in the Fila, and a control for it or none.
fn player(dir: &Path, with_control: Option<&Mixer>) -> Player {
    let (sink, _) = sink();
    let player = Player::new(sink).unwrap();
    let device = Device::default();
    player.set_output_factory(move |_| Box::new(device.clone()));
    let mixer = with_control.cloned();
    player.set_volume_finder(move |_| {
        mixer
            .clone()
            .map(|mixer| Volume::new(Box::new(Invented(mixer))).unwrap())
    });
    player.configure_exclusive(
        Settings {
            device: Some("hw:CARD=Audio,DEV=0".into()),
            dop: false,
        },
        None,
    );
    let path = dir.join("farol.wav");
    if !path.exists() {
        let samples: Vec<i16> = (0..44100 * 30)
            .map(|at: u32| (at % 200) as i16 * 20 - 2000)
            .collect();
        write_wav(&path, 44100, &samples);
    }
    let mut track = Track::from_path(&path);
    koema_onda::probe::fill(&mut track, &dir.join("cache"));
    track.title = "Farol de Papel".into();
    track.artist = "Marina Calado".into();
    track.album = "Maré Mansa".into();
    player.append(vec![track]);
    player
}

fn window(app: &gtk::Application, context: &glib::MainContext, player: &Player, dark: bool) -> Ui {
    let ui = Ui::new(app, player, &Look::new(dark));
    ui.window.set_default_size(1280, 420);
    ui.window.present();
    pump(context, 500);
    ui
}

/// The mode on, the warning answered "continue" as a person would, until the sound plays on the device.
fn hold(ui: &Ui, context: &glib::MainContext) {
    choose_exclusive(ui);
    ui.player.play();
    pump(context, 400);
    ui.warning()
        .expect("the warning is on the screen")
        .go
        .emit_clicked();
    wait(context, 20, "the device is Onda's", || {
        ui.player.exclusive_button() == Button::On
    });
    pump(context, 300);
}

#[test]
fn the_slider_is_the_devices_volume_when_it_has_a_control_and_greyed_out_when_it_has_none() {
    setup();
    let broadway = Broadway::start(66);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let out = pictures_dir();
    std::fs::create_dir_all(&out).unwrap();
    let work = temp();

    // ---- with a control ----
    let mixer = Mixer::default();
    mixer.now.set(16);
    let with = player(work.path(), Some(&mixer));
    with.set_volume(0.8);
    let ui = window(&app, &context, &with, true);
    assert!(ui.bar.volume.is_sensitive());
    assert_eq!(ui.bar.volume.tooltip_text().as_deref(), Some("Volume do Onda"));
    assert!((ui.bar.volume.value() - 0.8).abs() < 1e-9);

    choose_exclusive(&ui);
    with.play();
    pump(&context, 400);
    // the warning comes first, in this case too; the slider waits for the answer and nothing was looked at
    let warning = ui.warning().expect("the warning is on the screen");
    assert!(!ui.bar.volume.is_sensitive());
    assert!(
        ui.bar
            .volume
            .tooltip_text()
            .unwrap()
            .contains("volume do Onda não vale")
    );
    assert!(mixer.writes.borrow().is_empty());
    warning.go.emit_clicked();
    wait(&context, 20, "the device is Onda's", || {
        ui.player.exclusive_button() == Button::On
    });
    pump(&context, 300);
    assert_eq!(with.exclusive_button(), Button::On);
    // live, at the device's own level, with the device's name and nothing written
    assert!(ui.bar.volume.is_sensitive());
    assert!(
        (ui.bar.volume.value() - 0.25).abs() < 0.01,
        "{}",
        ui.bar.volume.value()
    );
    assert_eq!(
        ui.bar.volume.tooltip_text().as_deref(),
        Some("Volume do aparelho")
    );
    assert!(
        mixer.writes.borrow().is_empty(),
        "starting the mode wrote nothing"
    );
    ui.bar.freeze();
    ui.bar.show_position(Some(83_000_000_000), Some(245_000_000_000));
    shoot(
        &ui.window,
        &context,
        &out.join("volume-do-aparelho-01-com-controle-escuro.png"),
    );

    // the person moves it: the device moves, in its own steps, and the program's volume stays
    ui.bar.volume.set_value(0.5);
    assert_eq!(*mixer.writes.borrow(), [32]);
    assert_eq!(with.volume(), 0.8);
    // the device moved from outside: the slider follows it within the second
    mixer.now.set(48);
    with.tick(std::time::Instant::now());
    assert!((ui.bar.volume.value() - 0.75).abs() < 0.01);
    assert_eq!(*mixer.writes.borrow(), [32], "following the device wrote nothing");

    // back to the shared mode: the program's volume on the slider, the device left where the person put it
    choose_shared(&ui);
    pump(&context, 300);
    assert!(ui.bar.volume.is_sensitive());
    assert!((ui.bar.volume.value() - 0.8).abs() < 1e-9);
    assert_eq!(ui.bar.volume.tooltip_text().as_deref(), Some("Volume do Onda"));
    assert_eq!(mixer.now.get(), 48);
    assert_eq!(*mixer.writes.borrow(), [32]);
    with.stop();
    ui.window.destroy();
    pump(&context, 200);

    // the same in the light theme, for the picture
    let mixer = Mixer::default();
    mixer.now.set(16);
    let light = player(work.path(), Some(&mixer));
    let ui = window(&app, &context, &light, false);
    hold(&ui, &context);
    ui.bar.freeze();
    ui.bar.show_position(Some(83_000_000_000), Some(245_000_000_000));
    shoot(
        &ui.window,
        &context,
        &out.join("volume-do-aparelho-02-com-controle-claro.png"),
    );
    light.stop();
    ui.window.destroy();
    pump(&context, 200);

    // ---- with no control ----
    for (dark, name) in [(true, "escuro"), (false, "claro")] {
        let without = player(work.path(), None);
        let ui = window(&app, &context, &without, dark);
        hold(&ui, &context);
        assert_eq!(without.exclusive_button(), Button::On);
        assert!(!ui.bar.volume.is_sensitive());
        let reason = ui.bar.volume.tooltip_text().unwrap().to_string();
        assert!(reason.contains("não tem um controle de volume"), "{reason}");
        ui.bar.freeze();
        ui.bar.show_position(Some(83_000_000_000), Some(245_000_000_000));
        shoot(
            &ui.window,
            &context,
            &out.join(format!("volume-do-aparelho-03-sem-controle-{name}.png")),
        );
        without.stop();
        ui.window.destroy();
        pump(&context, 200);
    }
}
