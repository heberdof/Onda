//! The device's own volume in the exclusive mode, and what Onda tells the system about it: a device
//! and a mixer control of the test's own (a number in a cell), a private bus, no sound, no screen.

mod common;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use common::*;
use glib::{Variant, VariantDict, variant::ToVariant};
use koema_onda::{
    config::Settings,
    device_bus::{self, Service},
    player::{Button, Event, Player, StepRefused},
    track::Track,
};
use onda_exclusivo::{
    Capabilities, DeviceError, DeviceFormat, Listed, Output, Sample, Sink, Written,
    mixer::{Control, MixerError, Volume},
};

const NAME: &str = "hw:CARD=Audio,DEV=0";
const OTHER: &str = "hw:CARD=Other,DEV=0";

// ---- a device and a mixer control of the test's own ----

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

/// What the test sees of its control: where it is, every write it was given, how many times and for
/// which device it was looked for.
#[derive(Clone, Default)]
struct Mixer {
    now: Rc<Cell<i64>>,
    writes: Rc<RefCell<Vec<i64>>>,
    looked_for: Rc<RefCell<Vec<String>>>,
    broken: Rc<Cell<bool>>,
}

struct Invented {
    range: (i64, i64),
    mixer: Mixer,
}

impl Control for Invented {
    fn range(&self) -> (i64, i64) {
        self.range
    }
    fn get(&mut self) -> Result<i64, MixerError> {
        if self.mixer.broken.get() {
            return Err(MixerError("the control is gone".into()));
        }
        Ok(self.mixer.now.get())
    }
    fn set(&mut self, raw: i64) -> Result<(), MixerError> {
        assert!((self.range.0..=self.range.1).contains(&raw));
        self.mixer.writes.borrow_mut().push(raw);
        self.mixer.now.set(raw);
        Ok(())
    }
}

struct World {
    context: glib::MainContext,
    player: Player,
    mixer: Mixer,
    device: Device,
    _dir: tempfile::TempDir,
}

/// A player that names `NAME` for the exclusive mode, with a track of music in its Fila. The control is
/// a number of `range` at `start` for the devices that `has_control` says have one.
fn world(range: (i64, i64), start: i64, has_control: fn(&str) -> bool, body: impl FnOnce(&World)) {
    setup();
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let (sink, _) = sink();
            let player = Player::new(sink).unwrap();
            let device = Device::default();
            let made = device.clone();
            player.set_output_factory(move |_| Box::new(made.clone()));
            player.set_device_lister(|| {
                vec![
                    Listed {
                        name: NAME.into(),
                        label: "Conversor da Maré".into(),
                        kind: None,
                    },
                    Listed {
                        name: OTHER.into(),
                        label: "Fones da Joana".into(),
                        kind: None,
                    },
                ]
            });
            let mixer = Mixer::default();
            mixer.now.set(start);
            let kept = mixer.clone();
            player.set_volume_finder(move |name| {
                kept.looked_for.borrow_mut().push(name.to_owned());
                has_control(name).then(|| {
                    Volume::new(Box::new(Invented {
                        range,
                        mixer: kept.clone(),
                    }))
                    .unwrap()
                })
            });
            player.configure_exclusive(
                Settings {
                    device: Some(NAME.into()),
                    dop: false,
                },
                None,
            );
            let dir = temp();
            let path = path_in(&dir, "ciranda.wav");
            let samples: Vec<i16> = (0..44100 * 30)
                .map(|at: u32| (at % 200) as i16 * 20 - 2000)
                .collect();
            write_wav(&path, 44100, &samples);
            let mut track = Track::from_path(&path);
            koema_onda::probe::fill(&mut track, &dir.path().join("cache"));
            player.append(vec![track]);
            body(&World {
                context: context.clone(),
                player,
                mixer,
                device,
                _dir: dir,
            });
        })
        .unwrap();
}

fn always(_: &str) -> bool {
    true
}

fn never(_: &str) -> bool {
    false
}

impl World {
    /// The button on, the play asked for, the warning answered "continue", until the device is Onda's.
    fn hold(&self) {
        self.player.set_exclusive(true);
        self.player.play();
        assert!(self.player.waiting_for_confirmation(), "the warning comes first");
        self.player.confirm_exclusive();
        wait(&self.context, 20, "the device is Onda's", || {
            self.player.holds_device() && !self.device.0.lock().unwrap().is_empty()
        });
    }
}

#[test]
fn the_control_is_looked_for_only_after_the_warning_and_looking_changes_nothing() {
    world((0, 64), 16, always, |w| {
        // before anything: nothing was looked for, and nothing is the device's volume
        assert_eq!(w.player.device_volume(), None);
        w.player.set_exclusive(true);
        assert_eq!(w.player.device_volume(), None);
        w.player.play();
        pump(&w.context, 200);
        // the warning is on its way, and the mixer was not read or looked for
        assert!(w.player.waiting_for_confirmation());
        assert_eq!(w.player.exclusive_button(), Button::Asked);
        assert_eq!(w.player.device_volume(), None);
        assert!(w.player.step_device_volume(true).is_err());
        assert!(w.mixer.looked_for.borrow().is_empty());
        assert!(
            w.device.0.lock().unwrap().is_empty(),
            "nothing reached the device"
        );

        w.player.confirm_exclusive();
        wait(&w.context, 20, "the device is Onda's", || w.player.holds_device());
        // it starts at the device's own level, in the same 0 to 1 scale, and nothing was written
        assert_eq!(w.player.device_volume(), Some(0.25));
        assert_eq!(w.player.device_volume(), Some(0.25));
        assert_eq!(*w.mixer.looked_for.borrow(), [NAME]);
        assert!(
            w.mixer.writes.borrow().is_empty(),
            "the mode started without touching the volume"
        );
        assert!(w.player.held_device_has_volume());
        assert_eq!(w.player.held_device_label().as_deref(), Some("Conversor da Maré"));
    });
}

#[test]
fn the_slider_moves_the_device_in_its_steps_and_leaving_the_mode_gives_back_the_shared_volume() {
    world((0, 64), 16, always, |w| {
        w.player.set_volume(0.8);
        w.hold();
        assert!(!w.player.volume_applies());
        // the slider's value goes to the control's nearest step
        assert!(w.player.set_device_volume(0.5));
        assert_eq!(*w.mixer.writes.borrow(), [32]);
        assert_eq!(w.player.device_volume(), Some(0.5));
        assert!(w.player.set_device_volume(0.51));
        assert_eq!(w.mixer.now.get(), 33, "0.51 of 64 steps is the 33rd");
        assert!(w.player.set_device_volume(7.0));
        assert_eq!(w.mixer.now.get(), 64, "never past the end of the control");
        // the program's own volume is not what moves, and what the bus' Volume property sets (the
        // program's own volume) does not reach the device
        assert_eq!(w.player.volume(), 0.8);
        let writes = w.mixer.writes.borrow().len();
        w.player.set_volume(0.1);
        assert_eq!(w.mixer.writes.borrow().len(), writes);
        assert_eq!(w.player.device_volume(), Some(1.0));

        // out of the mode: the program's volume is the slider's again, the device is left where it was
        w.player.set_exclusive(false);
        assert!(w.player.volume_applies());
        assert_eq!(w.player.device_volume(), None);
        assert!(!w.player.set_device_volume(0.0));
        assert_eq!(w.player.volume(), 0.1);
        assert_eq!(w.mixer.now.get(), 64);
        assert_eq!(w.mixer.writes.borrow().len(), writes);
        assert_eq!(w.player.step_device_volume(false), Err(StepRefused::NotHolding));
    });
}

#[test]
fn a_device_with_no_control_has_no_volume_and_nothing_is_written() {
    world((0, 64), 16, never, |w| {
        w.hold();
        assert_eq!(w.player.device_volume(), None);
        assert_eq!(*w.mixer.looked_for.borrow(), [NAME]);
        assert!(
            !w.player.volume_applies(),
            "the program's volume does nothing here either"
        );
        assert!(!w.player.set_device_volume(0.5));
        assert_eq!(w.player.step_device_volume(true), Err(StepRefused::NoControl));
        assert!(!w.player.held_device_has_volume());
        assert!(w.mixer.writes.borrow().is_empty());
    });
}

#[test]
fn the_warning_comes_first_for_each_device_with_a_control_or_without() {
    world(
        (0, 64),
        16,
        |name| name == NAME,
        |w| {
            w.hold();
            assert!(w.player.device_volume().is_some());
            // another device: the warning again, and its control is not looked for before the answer
            w.player.set_exclusive(false);
            w.player.configure_exclusive(
                Settings {
                    device: Some(OTHER.into()),
                    dop: false,
                },
                None,
            );
            w.player.set_exclusive(true);
            w.player.play();
            pump(&w.context, 200);
            assert!(w.player.waiting_for_confirmation());
            assert!(!w.player.exclusive_confirmed());
            assert_eq!(w.player.device_volume(), None);
            assert_eq!(
                *w.mixer.looked_for.borrow(),
                [NAME],
                "the other device was not looked at"
            );
            w.player.confirm_exclusive();
            wait(&w.context, 20, "the other device is Onda's", || {
                w.player.held_device_label().as_deref() == Some("Fones da Joana")
            });
            assert_eq!(w.player.device_volume(), None, "this one has no control");
            assert_eq!(*w.mixer.looked_for.borrow(), [NAME, OTHER]);
        },
    );
}

#[test]
fn a_control_that_goes_away_is_dropped_and_the_screen_is_told() {
    world((0, 64), 16, always, |w| {
        let told = Rc::new(RefCell::new(Vec::new()));
        let kept = told.clone();
        w.player
            .connect(move |event| kept.borrow_mut().push(event.clone()));
        w.hold();
        assert!(w.player.device_volume().is_some());
        w.mixer.broken.set(true);
        assert_eq!(w.player.device_volume(), None);
        assert!(told.borrow().contains(&Event::DeviceVolume));
        w.mixer.broken.set(false);
        assert_eq!(
            w.player.device_volume(),
            None,
            "it is not trusted again in this session of the mode"
        );
    });
}

// ---- the bus ----

struct Wire {
    client: gio::DBusConnection,
    to: String,
    changes: Rc<RefCell<Vec<VariantDict>>>,
    _subscription: gio::SignalSubscription,
}

fn wire(w: &World, bus: &Bus) -> (Service, Wire) {
    let service_connection = bus.connect();
    let service = Service::start(&service_connection, &w.player).unwrap();
    let client = bus.connect();
    let changes: Rc<RefCell<Vec<VariantDict>>> = Rc::default();
    let kept = changes.clone();
    let subscription = client.subscribe_to_signal(
        None,
        Some("org.freedesktop.DBus.Properties"),
        Some("PropertiesChanged"),
        Some(device_bus::PATH),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            assert_eq!(
                signal.parameters.child_value(0).str(),
                Some(device_bus::INTERFACE)
            );
            kept.borrow_mut()
                .push(VariantDict::new(Some(&signal.parameters.child_value(1))));
        },
    );
    (
        service,
        Wire {
            client,
            to: service_connection.unique_name().unwrap().to_string(),
            changes,
            _subscription: subscription,
        },
    )
}

impl Wire {
    fn call(
        &self,
        w: &World,
        interface: &str,
        method: &str,
        args: Option<Variant>,
    ) -> Result<Variant, glib::Error> {
        w.context.block_on(self.client.call_future(
            Some(&self.to),
            device_bus::PATH,
            interface,
            method,
            args.as_ref(),
            None,
            gio::DBusCallFlags::NONE,
            3000,
        ))
    }

    fn all(&self, w: &World) -> VariantDict {
        let reply = self
            .call(
                w,
                "org.freedesktop.DBus.Properties",
                "GetAll",
                Some((device_bus::INTERFACE,).to_variant()),
            )
            .unwrap();
        VariantDict::new(Some(&reply.child_value(0)))
    }

    fn step(&self, w: &World, method: &str) -> Result<(), String> {
        self.call(w, device_bus::INTERFACE, method, None)
            .map(|_| ())
            .map_err(|e| {
                gio::DBusError::remote_error(&e)
                    .map(|n| n.to_string())
                    .unwrap_or(e.to_string())
            })
    }
}

fn level(all: &VariantDict) -> f64 {
    all.lookup::<f64>("Volume").unwrap().unwrap()
}

#[test]
fn the_system_is_told_what_is_held_and_its_volume_and_changes_are_signalled() {
    setup();
    let bus = Bus::start("device");
    world((0, 64), 16, always, |w| {
        let (_service, wire) = wire(w, &bus);
        // nothing held: it says so, with no name and no volume
        let all = wire.all(w);
        assert_eq!(all.lookup::<bool>("Holding").unwrap(), Some(false));
        assert_eq!(all.lookup::<String>("Device").unwrap().as_deref(), Some(""));
        assert_eq!(all.lookup::<bool>("HasVolume").unwrap(), Some(false));
        assert_eq!(level(&all), 0.0);

        w.hold();
        pump(&w.context, 300);
        let all = wire.all(w);
        assert_eq!(all.lookup::<bool>("Holding").unwrap(), Some(true));
        assert_eq!(
            all.lookup::<String>("Device").unwrap().as_deref(),
            Some("Conversor da Maré")
        );
        assert_eq!(all.lookup::<bool>("HasVolume").unwrap(), Some(true));
        assert_eq!(level(&all), 0.25);
        // the change to "holding" was signalled, with the name and the volume
        let said = wire.changes.borrow();
        assert!(
            said.iter()
                .any(|c| c.lookup::<bool>("Holding").unwrap() == Some(true))
        );
        assert!(
            said.iter()
                .any(|c| c.lookup::<f64>("Volume").unwrap() == Some(0.25))
        );
        drop(said);

        // the person's slider: the bus is told the new level
        wire.changes.borrow_mut().clear();
        assert!(w.player.set_device_volume(0.5));
        pump(&w.context, 300);
        assert!(
            wire.changes
                .borrow()
                .iter()
                .any(|c| c.lookup::<f64>("Volume").unwrap() == Some(0.5))
        );

        // the device moved from outside (a knob): the next look of the program, once a second, tells it
        wire.changes.borrow_mut().clear();
        w.mixer.now.set(48);
        w.player.tick(Instant::now());
        pump(&w.context, 300);
        assert!(
            wire.changes
                .borrow()
                .iter()
                .any(|c| c.lookup::<f64>("Volume").unwrap() == Some(0.75))
        );
        assert!(
            w.mixer.writes.borrow().iter().all(|&raw| raw == 32),
            "only the slider wrote"
        );

        // given back on a pause: no longer held, said so
        wire.changes.borrow_mut().clear();
        w.player.pause();
        pump(&w.context, 300);
        assert!(!w.player.holds_device());
        assert!(
            wire.changes
                .borrow()
                .iter()
                .any(|c| c.lookup::<bool>("Holding").unwrap() == Some(false))
        );
        let all = wire.all(w);
        assert_eq!(all.lookup::<bool>("HasVolume").unwrap(), Some(false));
    });
}

#[test]
fn a_step_of_the_system_moves_the_volume_one_step_and_never_more() {
    setup();
    let bus = Bus::start("steps");
    // 0..255 in a twentieth: a step is 12 of the control's own
    world((0, 255), 100, always, |w| {
        let (_service, wire) = wire(w, &bus);
        w.hold();
        let mut at = 100;
        for _ in 0..4 {
            wire.step(w, "VolumeUp").unwrap();
            assert_eq!(w.mixer.now.get() - at, 12);
            at = w.mixer.now.get();
        }
        wire.step(w, "VolumeDown").unwrap();
        assert_eq!(w.mixer.now.get(), at - 12);
        assert_eq!(
            w.mixer.writes.borrow().len(),
            5,
            "one write for each step and no other"
        );
        // at the ends it stops there
        w.mixer.now.set(250);
        wire.step(w, "VolumeUp").unwrap();
        assert_eq!(w.mixer.now.get(), 255);
        wire.step(w, "VolumeUp").unwrap();
        assert_eq!(w.mixer.now.get(), 255);
        w.mixer.now.set(5);
        wire.step(w, "VolumeDown").unwrap();
        assert_eq!(w.mixer.now.get(), 0);
        assert!(
            w.mixer
                .writes
                .borrow()
                .windows(2)
                .all(|pair| pair[0] != pair[1] || pair[0] == 255)
        );
        // the program's own volume was not touched by the system's steps
        assert_eq!(w.player.volume(), 1.0);
    });
}

#[test]
fn the_system_has_no_way_to_set_a_value_or_to_start_the_mode() {
    setup();
    let bus = Bus::start("refused");
    world((0, 64), 16, always, |w| {
        let (_service, wire) = wire(w, &bus);
        // the mode is off and the device is not held: the steps are refused with a plain error
        assert_eq!(wire.step(w, "VolumeUp"), Err(device_bus::NOT_HOLDING.into()));
        assert_eq!(wire.step(w, "VolumeDown"), Err(device_bus::NOT_HOLDING.into()));
        // and refusing them started nothing: the mode is off, no device was built, none was looked for
        assert_eq!(w.player.exclusive_button(), Button::Off);
        assert_eq!(w.player.outputs_built(), 0);
        assert!(w.mixer.looked_for.borrow().is_empty());
        assert!(!w.player.waiting_for_confirmation());

        // no method sets a value, and no property can be written
        for method in ["SetVolume", "Set", "Volume", "SetExclusive", "Confirm", "Play"] {
            assert!(
                wire.call(w, device_bus::INTERFACE, method, Some((0.9f64,).to_variant()))
                    .is_err(),
                "{method}"
            );
        }
        let set = wire.call(
            w,
            "org.freedesktop.DBus.Properties",
            "Set",
            Some((device_bus::INTERFACE, "Volume", 1.0f64.to_variant()).to_variant()),
        );
        assert!(set.is_err());
        assert!(w.mixer.writes.borrow().is_empty());

        // the mode on and asked, the warning waiting: the device is not held, still refused
        w.player.set_exclusive(true);
        w.player.play();
        pump(&w.context, 200);
        assert!(w.player.waiting_for_confirmation());
        assert_eq!(wire.step(w, "VolumeUp"), Err(device_bus::NOT_HOLDING.into()));
        assert!(
            w.mixer.looked_for.borrow().is_empty(),
            "no control was looked for before the answer"
        );
        assert!(w.mixer.writes.borrow().is_empty());
    });
}

#[test]
fn a_held_device_with_no_control_refuses_the_steps_with_a_plain_error() {
    setup();
    let bus = Bus::start("nocontrol");
    world((0, 64), 16, never, |w| {
        let (_service, wire) = wire(w, &bus);
        w.hold();
        pump(&w.context, 300);
        let all = wire.all(w);
        assert_eq!(all.lookup::<bool>("Holding").unwrap(), Some(true));
        assert_eq!(all.lookup::<bool>("HasVolume").unwrap(), Some(false));
        assert_eq!(wire.step(w, "VolumeUp"), Err(device_bus::NO_CONTROL.into()));
        assert_eq!(wire.step(w, "VolumeDown"), Err(device_bus::NO_CONTROL.into()));
        assert!(w.mixer.writes.borrow().is_empty());
    });
}
