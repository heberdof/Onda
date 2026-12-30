//! The exclusive mode on the screen and on the bus: the button in its three states, the volume
//! warning, the Sinal, what the mode takes away (the program's volume) with the reason given, the
//! track the device does not take marked in the Fila, the progress bar that can be dragged, and MPRIS
//! seeking in this mode. A private display, a private bus, a device of the test's own, no sound.

mod common;
mod names;
mod widgets;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use common::*;
use glib::variant::ToVariant;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    config::Settings,
    look::Look,
    mpris::{self, Hooks, Service},
    player::{Button, Player, State},
    signal::Signal,
    track::Track,
    ui::{self, Page, Ui},
};
use names::has_label;
use onda_exclusivo::{
    Capabilities, DeviceError, DeviceErrorKind, DeviceFormat, Output, Sample, Sink, Written,
};

/// A device that keeps what it is given, and takes 16 bits at 44.1 and 48 kHz. While the second lock is
/// held it does not answer what it takes: a slow device. While the last is true it is unplugged.
#[derive(Clone, Default)]
struct Device(Arc<Mutex<Vec<u8>>>, Arc<Mutex<()>>, Arc<AtomicBool>);

struct Writes(Device);

impl Output for Device {
    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        drop(self.1.lock().unwrap());
        Ok(Capabilities {
            samples: vec![Sample::S16],
            rates: vec![44100, 48000],
            channels: vec![2],
            dsd: vec![],
        })
    }

    fn open(&mut self, _: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        if self.2.load(Ordering::Relaxed) {
            return Err(DeviceError::new(DeviceErrorKind::Gone, "unplugged"));
        }
        Ok(Box::new(Writes(self.clone())))
    }
}

impl Sink for Writes {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        std::thread::sleep(Duration::from_millis(15));
        if (self.0).2.load(Ordering::Relaxed) {
            return Err(DeviceError::new(DeviceErrorKind::Gone, "unplugged"));
        }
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

fn walk(widget: &gtk::Widget, found: &mut Vec<gtk::Widget>) {
    found.push(widget.clone());
    let mut child = widget.first_child();
    while let Some(c) = child {
        walk(&c, found);
        child = c.next_sibling();
    }
}

fn texts_in(widget: &gtk::Widget) -> Vec<String> {
    let mut all = Vec::new();
    walk(widget, &mut all);
    all.iter()
        .filter_map(|w| w.downcast_ref::<gtk::Label>().map(|l| l.text().to_string()))
        .collect()
}

#[test]
fn the_button_the_warning_the_sinal_and_what_the_mode_takes_away_are_on_the_screen() {
    setup();
    // the test backend of the toolkit keeps what each widget says to a screen reader
    // SAFETY: nothing else is running yet in this process.
    unsafe { std::env::set_var("GTK_A11Y", "test") };
    let broadway = Broadway::start(64);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let (sink, shared) = sink();
    let player = Player::new(sink).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1280, 800);
    ui.window.present();
    pump(&context, 500);

    // no device named: asking for the exclusive mode in the settings says what is missing; nothing is built
    assert!(
        !ui.bar.signal.is_visible(),
        "nothing of the mode is on the bar in the shared mode"
    );
    assert!(
        ui.bar.volume.is_sensitive(),
        "the program's volume works in the shared mode"
    );
    assert_eq!(player.outputs_built(), 0);
    ui.show(Page::Settings);
    choose_exclusive(&ui);
    assert_eq!(
        player.exclusive_button(),
        Button::Off,
        "asking for it with no device turns nothing on"
    );
    assert!(ui.settings.shared.is_active() && !ui.settings.exclusive.is_active());
    assert!(
        ui.settings.message.is_visible() && ui.settings.message.text().contains("precisa de um aparelho"),
        "{}",
        ui.settings.message.text()
    );
    assert_eq!(player.outputs_built(), 0);
    ui.show(Page::Fila);

    // a device named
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
    assert!(ui.settings.exclusive.is_sensitive());
    assert!(!ui.bar.signal.is_visible());

    let dir = temp();
    let high = path_in(&dir, "alta.wav");
    let good = path_in(&dir, "boa.wav");
    let samples: Vec<i16> = (0..44100 * 6)
        .map(|at: u32| (at % 200) as i16 * 20 - 2000)
        .collect();
    write_wav(&good, 44100, &samples);
    write_wav(&high, 96000, &vec![500; 96000]);
    player.append(vec![Track::from_path(&high), Track::from_path(&good)]);
    pump(&context, 200);

    // turned on in the settings: "asked", the dot is there but off; the warning waits for the first sound
    choose_exclusive(&ui);
    assert_eq!(player.exclusive_button(), Button::Asked);
    assert!(ui.settings.exclusive.is_active() && !ui.settings.shared.is_active());
    assert!(ui.bar.signal.is_visible() && ui.bar.signal_dot().has_css_class("ponto-apagado"));
    assert_eq!(ui.bar.signal.tooltip_text().unwrap(), "Pedindo o aparelho");
    assert!(!ui.bar.volume.is_sensitive(), "the level is the device's own");
    let volume_reason = ui.bar.volume.tooltip_text().unwrap().to_string();
    assert!(
        volume_reason.contains("volume do Onda não vale"),
        "{volume_reason}"
    );
    assert!(ui.warning().is_none());

    // playing asks for the warning, and nothing reaches the device while it is on the screen
    player.play();
    pump(&context, 400);
    let warning = ui.warning().expect("the warning is on the screen");
    assert!(warning.window.is_visible());
    assert!(warning.window.is_modal());
    assert!(
        texts_in(warning.window.upcast_ref())
            .iter()
            .any(|t| t.contains("volume do próprio aparelho"))
    );
    assert_eq!(player.outputs_built(), 0);
    assert!(device.0.lock().unwrap().is_empty());
    assert_eq!(player.state(), State::Stopped);
    // "Cancelar" is the one with the focus: Enter alone does not start the sound
    assert_eq!(
        gtk::prelude::GtkWindowExt::focus(&warning.window),
        Some(warning.cancel.clone().upcast())
    );

    // closing the window of the warning is "Cancelar": the button goes back to off and nothing starts
    warning.window.close();
    pump(&context, 300);
    assert!(ui.warning().is_none());
    assert_eq!(player.exclusive_button(), Button::Off);
    assert!(ui.settings.shared.is_active() && !ui.bar.signal.is_visible());
    assert!(ui.bar.volume.is_sensitive());
    assert_eq!(player.outputs_built(), 0);

    // by the keyboard: the option takes the focus like any radio button, and Escape is "Cancelar" too
    assert!(ui.settings.exclusive.is_focusable() && ui.settings.exclusive.is_sensitive());
    choose_exclusive(&ui);
    player.play();
    pump(&context, 300);
    let warning = ui.warning().expect("the warning for the keyboard");
    let controllers = warning.window.observe_controllers();
    let escape = (0..controllers.n_items())
        .filter_map(|at| controllers.item(at))
        .filter_map(|c| c.downcast::<gtk::EventControllerKey>().ok())
        .next()
        .expect("the window listens to keys");
    let handled: bool = escape.emit_by_name(
        "key-pressed",
        &[
            &glib::translate::IntoGlib::into_glib(gtk::gdk::Key::Escape),
            &0u32,
            &gtk::gdk::ModifierType::empty(),
        ],
    );
    assert!(handled);
    pump(&context, 300);
    assert!(ui.warning().is_none());
    assert_eq!(player.exclusive_button(), Button::Off, "Escape cancelled");
    assert_eq!(player.outputs_built(), 0);

    // again, and this time "Continuar"
    choose_exclusive(&ui);
    player.play();
    pump(&context, 300);
    let warning = ui.warning().expect("the warning again");
    // the device is slow to answer, so the bar has shown the first track (one second long) by the time the
    // device refuses it
    let slow = device.1.lock().unwrap();
    warning.go.emit_clicked();
    wait(&context, 20, "the bar follows the first track", || {
        ui.bar.position.is_sensitive() && player.position().is_some()
    });
    pump(&context, 300);
    assert_eq!(ui.bar.position.adjustment().upper(), 1.0);
    drop(slow);
    // the first track is one the device does not take (96 kHz), and nobody knew beforehand: when its
    // turn comes the person is asked, and the answer "Pular estas" goes on to the next
    wait(&context, 20, "the question about the refused track", || {
        ui.asking().is_some()
    });
    ui.asking().unwrap().skip.emit_clicked();
    wait(&context, 20, "the device plays", || {
        player.exclusive_button() == Button::On && player.signal().name() == "Bit a bit"
    });
    assert!(ui.warning().is_none());
    assert_eq!(player.signal().format().as_deref(), Some("16 bits · 44,1 kHz"));
    assert!(player.signal().chip().is_none());
    assert!(ui.settings.exclusive.is_active());
    // the bar shows only the dot, lit, with the mode and the format said where the pointer is
    assert!(ui.bar.signal.is_visible() && ui.bar.signal.is_mapped());
    assert!(
        ui.bar.signal_dot().has_css_class("ponto-bit") && !ui.bar.signal_dot().has_css_class("ponto-apagado")
    );
    assert_eq!(
        ui.bar.signal.tooltip_text().unwrap(),
        "Modo exclusivo · Bit a bit · 16 bits · 44,1 kHz"
    );
    // the screen reader is told the state: the mode and the Sinal
    assert!(has_label(
        &ui.bar.signal,
        "Modo do som: exclusivo, sinal: Bit a bit."
    ));
    // a click on the dot opens the settings
    ui.bar.signal.emit_clicked();
    assert_eq!(ui.current_page(), Page::Settings);
    ui.show(Page::Fila);
    assert!(!ui.bar.volume.is_sensitive(), "the program's volume is not used");
    wait(&context, 20, "the position can be dragged", || {
        ui.bar.position.is_sensitive()
    });
    assert!(ui.bar.position.tooltip_text().is_none());
    assert_eq!(shared.frames(), 0, "the shared sink got nothing");
    // the first track was refused by the device (96 kHz): marked in the Fila with the reason
    let fila = texts_in(ui.fila.root.upcast_ref());
    assert!(
        fila.iter().any(|t| t
            .contains("Não toca no modo exclusivo: o arquivo é de 96 kHz e o aparelho aceita até 48 kHz")),
        "{fila:?}"
    );
    let again = player.tracks();
    assert!(again[0].refusal.is_some() && again[0].problem.is_none());
    assert_eq!(
        player.current(),
        Some(1),
        "and the Fila went on to the one that plays"
    );
    // nothing but the file's own samples, bit for bit
    let got = device.0.lock().unwrap().clone();
    let expected: Vec<u8> = samples[..got.len() / 4]
        .iter()
        .flat_map(|s| {
            let b = s.to_le_bytes();
            [b[0], b[1], b[0], b[1]]
        })
        .collect();
    assert!(got == expected);

    // the progress bar is dragged: the sound moves to the place, and goes on from it
    let before = player.position().unwrap();
    let handled: bool = ui
        .bar
        .position
        .emit_by_name("change-value", &[&gtk::ScrollType::Jump, &5.0f64]);
    assert!(!handled, "the bar's own handler goes on");
    let at = player.position().unwrap();
    assert!(
        at >= 5_000_000_000 && at > before && at < 5_600_000_000,
        "the bar moved the sound: {before} to {at}"
    );

    // the cable pulled and put back: what is said of it goes when the music comes back, each time
    for pull in 1..=2 {
        device.2.store(true, Ordering::Relaxed);
        wait(&context, 20, "the device is gone", || {
            player.state() == State::Paused
        });
        let said = ui.fila.notice_text();
        assert!(said.contains("O aparelho foi perdido"), "pull {pull}: {said}");
        // asked to play with the cable still out: the message does not go and come back
        player.play();
        assert_eq!(player.state(), State::Playing);
        wait(&context, 20, "the device does not open", || {
            assert!(!ui.fila.notice_text().is_empty(), "pull {pull}: nothing is said");
            player.state() != State::Playing
        });
        let said = ui.fila.notice_text();
        assert!(
            said.contains("Não foi possível abrir o aparelho"),
            "pull {pull}: {said}"
        );
        device.2.store(false, Ordering::Relaxed);
        player.play();
        wait(&context, 20, "the music comes back", || {
            player.signal() != Signal::Off
        });
        let said = ui.fila.notice_text();
        assert!(!said.contains("aparelho"), "pull {pull}: {said}");
    }
    // pulled again, and the person goes on in the shared mode: it is over there too
    device.2.store(true, Ordering::Relaxed);
    wait(&context, 20, "the device is gone", || {
        player.state() == State::Paused
    });
    assert!(ui.fila.notice_text().contains("O aparelho foi perdido"));

    // turned off, by the other option of the settings (as a screen reader does it): the shared mode, the volume back,
    // no dot, the marks gone
    ui.settings
        .shared
        .activate_action(&format!("onda.{}", ui::press_name()), None)
        .expect("a screen reader has something to do on it");
    assert_eq!(player.exclusive_button(), Button::Off);
    assert!(ui.bar.volume.is_sensitive());
    assert!(!ui.bar.signal.is_visible());
    assert!(ui.settings.shared.is_active());
    assert!(player.tracks()[0].refusal.is_none());
    player.play();
    wait(&context, 20, "the shared sink plays it", || {
        shared.frames() > 1000
    });
    assert_eq!(ui.fila.notice_text(), "");
    // at every change of track the slider is measured for the new one before anything else happens (the
    // loop does not turn here): a click then goes where it falls in the track that plays, not where it
    // would in the one before, longer or shorter
    let slider = ui.bar.position.adjustment();
    pump(&context, 300);
    assert!(slider.upper() == 6.0 && slider.value() > 0.0);
    for (index, seconds) in [(0, 1.0), (1, 6.0)] {
        player.play_index(index);
        assert_eq!((slider.upper(), slider.value()), (seconds, 0.0), "track {index}");
    }
    // the Fila ends and its first track is the current one again: nothing plays, so nothing can be moved
    wait(&context, 20, "the last track can be moved", || {
        ui.bar.position.is_sensitive()
    });
    player.next();
    assert_eq!((player.state(), player.current()), (State::Stopped, Some(0)));
    assert!(!ui.bar.position.is_sensitive(), "the Fila is over");
    player.stop();
    ui.window.destroy();
    pump(&context, 200);
}

#[test]
fn the_bus_says_it_can_seek_in_the_exclusive_mode_and_a_seek_moves_the_sound() {
    setup();
    let bus = Bus::start("excl-mpris");
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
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
            let path = path_in(&dir, "a.wav");
            write_wav(&path, 44100, &vec![700; 44100 * 6]);
            let mut track = Track::from_path(&path);
            track.duration = Some(6_000_000_000);
            track.read = true;
            player.append(vec![track]);
            let hooks = Hooks {
                raise: Box::new(|| {}),
                quit: Box::new(|| {}),
                open: Box::new(|_| {}),
            };
            let _service = Service::start(&bus.connect(), &player, hooks).unwrap();
            let client = bus.connect();
            let property = |name: &str| -> glib::Variant {
                context
                    .block_on(client.call_future(
                        Some(mpris::BUS_NAME),
                        mpris::PATH,
                        mpris::PROPERTIES,
                        "Get",
                        Some(&(mpris::PLAYER, name).to_variant()),
                        None,
                        gio::DBusCallFlags::NONE,
                        3000,
                    ))
                    .unwrap()
                    .child_value(0)
                    .as_variant()
                    .unwrap()
            };
            // the shared mode can seek
            player.play();
            wait(&context, 20, "it plays", || player.position().is_some());
            assert_eq!(property("CanSeek").get::<bool>(), Some(true));
            player.set_exclusive(true);
            player.confirm_exclusive();
            wait(&context, 20, "it plays on the device", || {
                player.exclusive_button() == Button::On && !device.0.lock().unwrap().is_empty()
            });
            // it still can: the property reads true
            assert_eq!(property("CanSeek").get::<bool>(), Some(true));
            wait(&context, 20, "the position moves", || {
                player.position().is_some_and(|p| p > 100_000_000)
            });
            let before = player.position().unwrap();
            let call = |method: &str, args: glib::Variant| {
                context.block_on(client.call_future(
                    Some(mpris::BUS_NAME),
                    mpris::PATH,
                    mpris::PLAYER,
                    method,
                    Some(&args),
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                ))
            };
            call("Seek", (3_000_000i64,).to_variant()).unwrap();
            let after = player.position().unwrap();
            assert!(
                after >= before + 3_000_000_000 && after < before + 4_500_000_000,
                "it jumped 3 seconds: {before} to {after}"
            );
            assert_eq!(
                player.current(),
                Some(0),
                "and was not taken for the end of the track"
            );
            // SetPosition is absolute, for the track that plays
            let metadata = property("Metadata");
            let id = glib::VariantDict::new(Some(&metadata))
                .lookup_value("mpris:trackid", None)
                .unwrap();
            let path = glib::variant::ObjectPath::try_from(id.str().unwrap().to_owned()).unwrap();
            call("SetPosition", (path, 1_000_000i64).to_variant()).unwrap();
            let after = player.position().unwrap();
            assert!(
                after >= 1_000_000_000 && after < 2_500_000_000,
                "back to 1 s: {after}"
            );
            player.stop();
        })
        .unwrap();
}

/// Any program on the bus can send the largest or the smallest number: the program stays up and does
/// what the standard says (before the start: the start; past the end: the next track; a position
/// outside the track: nothing), in the shared mode and in the exclusive one.
#[test]
fn extreme_numbers_in_seek_and_setposition_change_nothing_they_should_not() {
    setup();
    let bus = Bus::start("extremes");
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let (sink, _) = sink();
            let player = Player::new(sink).unwrap();
            player.set_output_factory(|_| Box::new(Device::default()));
            player.configure_exclusive(
                Settings {
                    device: Some("test_file".into()),
                    dop: false,
                },
                None,
            );
            let dir = temp();
            let mut tracks = Vec::new();
            for name in ["a.wav", "b.wav"] {
                let path = path_in(&dir, name);
                write_wav(&path, 44100, &vec![700; 44100 * 6]);
                let mut track = Track::from_path(&path);
                track.duration = Some(6_000_000_000);
                track.read = true;
                tracks.push(track);
            }
            player.append(tracks);
            let hooks = Hooks {
                raise: Box::new(|| {}),
                quit: Box::new(|| {}),
                open: Box::new(|_| {}),
            };
            let _service = Service::start(&bus.connect(), &player, hooks).unwrap();
            let client = bus.connect();
            let call = |method: &str, args: glib::Variant| {
                context.block_on(client.call_future(
                    Some(mpris::BUS_NAME),
                    mpris::PATH,
                    mpris::PLAYER,
                    method,
                    Some(&args),
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                ))
            };
            let trackid = || {
                let reply = context
                    .block_on(client.call_future(
                        Some(mpris::BUS_NAME),
                        mpris::PATH,
                        mpris::PROPERTIES,
                        "Get",
                        Some(&(mpris::PLAYER, "Metadata").to_variant()),
                        None,
                        gio::DBusCallFlags::NONE,
                        3000,
                    ))
                    .unwrap();
                let metadata = reply.child_value(0).as_variant().unwrap();
                let id = glib::VariantDict::new(Some(&metadata))
                    .lookup_value("mpris:trackid", None)
                    .unwrap();
                glib::variant::ObjectPath::try_from(id.str().unwrap().to_owned()).unwrap()
            };
            for exclusive in [false, true] {
                if exclusive {
                    player.set_exclusive(true);
                    player.confirm_exclusive();
                }
                player.play_index(0);
                wait(&context, 20, "it plays", || {
                    player.position().is_some_and(|p| p > 100_000_000)
                        && (!exclusive || player.exclusive_button() == Button::On)
                });
                // the start, whatever is asked before it
                for offset in [i64::MIN, i64::MIN / 1000 - 1, -1_000_000_000_000] {
                    call("Seek", (offset,).to_variant()).expect("answered");
                    let at = player.position().unwrap();
                    assert!(
                        at < 1_500_000_000,
                        "before the start is the start: {at} ({offset})"
                    );
                    assert_eq!(player.current(), Some(0));
                }
                // a position outside the track, or not a position: nothing moves it
                let id = trackid();
                for position in [i64::MAX, i64::MIN, i64::MAX / 1000 + 1, -1, 7_000_000] {
                    let before = player.position().unwrap();
                    call("SetPosition", (id.clone(), position).to_variant()).expect("answered");
                    let after = player.position().unwrap();
                    assert!(after < before + 1_500_000_000, "{position} moved it to {after}");
                    assert_eq!(player.current(), Some(0));
                }
                // past the end: the next track
                call("Seek", (i64::MAX,).to_variant()).expect("answered");
                assert_eq!(player.current(), Some(1), "past the end is the next track");
                call("Seek", (i64::MAX / 1000 + 1,).to_variant()).expect("answered");
                // the program is still up and answering
                assert!(call("Pause", ().to_variant()).is_ok());
                player.stop();
            }
        })
        .unwrap();
}
