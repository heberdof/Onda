//! The scene of the tests about the tracks a device does not take, as a person sees it: a window, a
//! player with a device of the test's own (it keeps what it is given and takes up to 24 bits at up to
//! 192 kHz), and a Fila of tracks written by the test with made-up titles, two of them too much for the
//! device.
#![allow(dead_code)]

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{config::Settings, look::Look, player::Player, track::Track, ui::Ui};
use onda_exclusivo::{Capabilities, DeviceError, DeviceFormat, Output, Sample, Sink, Written};

use super::{formats::write_pcm, *};

/// What the device was given.
#[derive(Clone, Default)]
pub struct Device(pub Arc<Mutex<Vec<u8>>>);

struct Writes(Device, usize);

impl Output for Device {
    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        Ok(Capabilities {
            samples: vec![Sample::S16, Sample::S24],
            rates: vec![44100, 48000, 88200, 96000, 176400, 192000],
            channels: vec![2],
            dsd: vec![],
        })
    }

    fn open(&mut self, format: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        Ok(Box::new(Writes(self.clone(), format.frame_bytes())))
    }
}

impl Sink for Writes {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        std::thread::sleep(Duration::from_millis(15));
        (self.0).0.lock().unwrap().extend_from_slice(frames);
        Ok(Written {
            frames: frames.len() / self.1,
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

/// (title, artist, album, rate, bits, seconds): the ones before the first the device does not take are
/// short, so that the question comes soon; the last one is long enough to be playing in a picture.
pub const FILA: &[(&str, &str, &str, u32, u16, u32)] = &[
    ("Farol de Papel", "Marina Calado", "Maré Mansa", 44100, 16, 3),
    ("Janela para o Mar", "Marina Calado", "Maré Mansa", 48000, 16, 3),
    (
        "Ciranda do Fim da Tarde",
        "Tião do Cavaquinho",
        "Rua das Jabuticabeiras",
        96000,
        24,
        3,
    ),
    (
        "Pedra e Brisa",
        "Orquestra Vale Verde",
        "Pedra e Brisa",
        44100,
        16,
        3,
    ),
    ("Varanda Azul", "Nuvem de Prata", "Varanda Azul", 384000, 32, 6),
    ("Luz de Sábado", "Lia Sampaio", "Luz de Sábado", 352800, 32, 2),
    (
        "Mapa de Estrelas",
        "Marina Calado",
        "Mapa de Estrelas",
        48000,
        16,
        30,
    ),
];

/// The folder of the files and the files, read (as the program's reader has them) with their made-up tags.
pub fn write_fila(dir: &tempfile::TempDir) -> Vec<Track> {
    let cache = dir.path().join("cache");
    FILA.iter()
        .enumerate()
        .map(|(at, (title, artist, album, rate, bits, seconds))| {
            let path = path_in(dir, &format!("{at}.wav"));
            write_pcm(&path, *rate, 2, *bits, rate * seconds);
            let mut track = Track::from_path(&path);
            koema_onda::probe::fill(&mut track, &cache);
            track.title = title.to_string();
            track.artist = artist.to_string();
            track.album = album.to_string();
            track.duration = Some(u64::from(*seconds) * 1_000_000_000);
            track
        })
        .collect()
}

pub struct Scene {
    pub ui: Ui,
    pub player: Player,
    pub device: Device,
    pub shared: Capture,
    pub context: glib::MainContext,
    pub dir: tempfile::TempDir,
}

/// A window of `size` with the Fila in it and the exclusive mode on a device, the volume warning not
/// yet answered; `play` then gives the warning, and `ask` goes on until the question is on the screen.
pub fn scene(app: &gtk::Application, look: &Look, size: (i32, i32)) -> Scene {
    let context = glib::MainContext::default();
    let (sink, shared) = sink();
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
    player.append(write_fila(&dir));
    let ui = Ui::new(app, &player, look);
    ui.bar.freeze();
    ui.window.set_default_size(size.0, size.1);
    ui.window.present();
    pump(&context, 500);
    Scene {
        ui,
        player,
        device,
        shared,
        context,
        dir,
    }
}

impl Scene {
    /// Turns the mode on, plays, answers the volume warning "Continuar", and waits for the question:
    /// the first track plays, the device says what it takes, and the first track it does not take has its
    /// turn.
    pub fn ask(&self) {
        choose_exclusive(&self.ui);
        self.player.play();
        wait(&self.context, 20, "the volume warning", || {
            pump(&self.context, 50);
            self.ui.warning().is_some()
        });
        self.ui.warning().unwrap().go.emit_clicked();
        // the first track plays to its end quickly when the test shortens it: the device takes what it is given
        wait(&self.context, 120, "the question", || {
            pump(&self.context, 50);
            self.ui.asking().is_some()
        });
        pump(&self.context, 300);
    }
}
