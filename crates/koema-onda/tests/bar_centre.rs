//! The control bar keeps the transport at its exact centre, at any width, in the shared mode and in the
//! exclusive one, and has no list of the mode: what does not fit gives way (the title ellipsizes, then the
//! words of the track go, then the volume slider becomes its button). On the private display; no sound
//! leaves the process. One test function: GTK lives in one thread, and this binary has one display.

mod common;
mod widgets;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    config::Settings,
    look::Look,
    player::{Button, Player, State},
    track::Track,
    ui::{Bar, Ui},
};
use onda_exclusivo::{Capabilities, DeviceError, DeviceFormat, Output, Sample, Sink, Written};
use widgets::{all_widgets, player_with_songs};

/// A device that keeps what it is given, and takes 16 bits at 44.1 kHz.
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
        std::thread::sleep(Duration::from_millis(15));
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

/// The bar at three widths: wide, the narrow of the first picture of the bar (600), and narrower still
/// (the window stops where its own least width is). The transport is centred at each, and the sides
/// give way in the order: words shrink and go, then the volume slider becomes its button.
fn at_three_widths(ui: &Ui, context: &glib::MainContext, what: &str) -> Vec<(i32, i32)> {
    let mut seen = Vec::new();
    let bar: &Bar = &ui.bar;
    ui.window.set_default_size(1400, 800);
    pump(context, 900);
    assert_centred(bar, &format!("{what}, wide"));
    assert!(
        bar.volume.is_mapped() && !bar.volume_button.is_visible(),
        "{what}: wide, the slider"
    );
    assert!(bar.title.is_mapped(), "{what}: wide, the words of the track");
    seen.push((ui.window.width(), bar.root.width()));
    for width in [600, 520] {
        narrow_to(&ui.window, context, width);
        pump(context, 700);
        assert_centred(bar, &format!("{what}, {width}"));
        seen.push((ui.window.width(), bar.root.width()));
        // the order of giving way: the slider is only given up when the words are already gone
        if bar.volume_button.is_visible() {
            assert!(
                !bar.title.is_mapped(),
                "{what}, {width}: the words go before the slider"
            );
        }
        assert!(
            bar.mini.is_mapped() && bar.fullscreen.is_mapped() && bar.play.is_mapped(),
            "{what}, {width}: the rest stays"
        );
        assert!(
            bar.volume.is_mapped() || bar.volume_button.is_mapped(),
            "{what}, {width}: the volume stays"
        );
        // nothing wraps: the controls are on one line, and none is beyond the bar
        let line = bar.play.compute_bounds(&bar.root).unwrap().center().y();
        for button in [
            &bar.repeat,
            &bar.back,
            &bar.previous,
            &bar.next,
            &bar.forward,
            &bar.shuffle,
        ] {
            let bounds = button.compute_bounds(&bar.root).unwrap();
            assert!((bounds.center().y() - line).abs() < 1.0);
            assert!(bounds.x() >= 0.0 && bounds.x() + bounds.width() <= bar.root.width() as f32);
        }
    }
    seen
}

#[test]
fn the_transport_is_at_the_centre_at_any_width_and_the_mode_is_not_on_the_bar() {
    setup();
    let broadway = Broadway::start(92);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();

    // the shared mode, with music
    let player = player_with_songs(3);
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    pump(&context, 600);
    ui.bar.show_state(State::Playing);
    let seen = at_three_widths(&ui, &context, "shared");
    eprintln!("widths (window, bar): {seen:?}");
    // no list of the mode on the bar, and nothing of the mode in the shared mode
    let words: Vec<String> = all_widgets(&ui.window)
        .into_iter()
        .filter(|w| w.is_ancestor(&ui.bar.root))
        .filter_map(|w| w.downcast_ref::<gtk::Label>().map(|l| l.text().to_string()))
        .collect();
    assert!(
        !words.iter().any(|t| t.contains("Modo ")),
        "no word of the mode on the bar: {words:?}"
    );
    let menus = all_widgets(&ui.window)
        .into_iter()
        .filter(|w| w.is_ancestor(&ui.bar.root) && w.is::<gtk::MenuButton>())
        .count();
    assert_eq!(menus, 1, "the only menu button of the bar is the volume's");
    assert!(!ui.bar.signal.is_visible());
    ui.window.destroy();
    pump(&context, 300);

    // the exclusive mode, chosen in the settings: the dot, and the transport still at the centre
    let (sink, _) = sink();
    let player = Player::new(sink).unwrap();
    let device = Device::default();
    let made = device.clone();
    player.set_output_factory(move |_| Box::new(made.clone()));
    player.configure_exclusive(
        Settings {
            device: Some("test_file".into()),
            dop: false,
        },
        None,
    );
    let dir = temp();
    let song = path_in(&dir, "farol.wav");
    write_wav(&song, 44100, &vec![700; 44100 * 8]);
    player.append(vec![Track::from_path(&song)]);
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    pump(&context, 600);
    assert!(!ui.bar.signal.is_visible(), "no dot before the mode is chosen");
    choose_exclusive(&ui);
    player.play();
    pump(&context, 400);
    ui.warning()
        .expect("the warning for this device")
        .go
        .emit_clicked();
    wait(&context, 20, "the device plays", || {
        pump(&context, 50);
        player.exclusive_button() == Button::On && player.signal().name() == "Bit a bit"
    });
    assert!(
        ui.bar.signal.is_visible(),
        "the dot is on the bar in the exclusive mode"
    );
    let seen = at_three_widths(&ui, &context, "exclusive");
    eprintln!("widths with the dot (window, bar): {seen:?}");
    assert!(ui.bar.signal.is_mapped());
    // a click on it leads to the settings
    ui.bar.signal.emit_clicked();
    assert_eq!(ui.current_page(), koema_onda::ui::Page::Settings);
    choose_shared(&ui);
    pump(&context, 400);
    assert!(
        !ui.bar.signal.is_visible(),
        "no dot once the mode is shared again"
    );
    player.stop();
    ui.window.destroy();
    pump(&context, 200);
}
