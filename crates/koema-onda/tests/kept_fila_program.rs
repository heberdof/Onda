//! The program itself brings back the Fila it had: killed, and closed by the person. It runs as a child of the test, on a
//! private bus and a private display, with a sink that drops the sound.

mod common;

use std::process::{Command, Stdio};

use common::*;
use glib::variant::ToVariant;
use koema_onda::{
    library::{KeptFila, Library},
    track::Track,
};

const SECOND: u64 = 1_000_000_000;

#[test]
fn killed_or_closed_the_program_opens_again_with_its_fila_in_silence() {
    setup();
    glib::MainContext::new().with_thread_default(run).unwrap();
}

fn run() {
    let bus = Bus::start("kept");
    let display = Broadway::start(64);
    let dir = temp();
    let songs = [path_in(&dir, "uma.wav"), path_in(&dir, "duas.wav")];
    for song in &songs {
        write_wav(song, 44100, &vec![300; 44100 * 20]);
    }
    let data = path_in(&dir, "data");
    let fila = KeptFila {
        tracks: songs
            .iter()
            .map(|song| Track {
                // a song whose length is not known yet cannot be moved in
                of_library: true,
                duration: Some(20 * SECOND),
                ..Track::from_path(song)
            })
            .collect(),
        current: Some(1),
        position: 5 * SECOND,
        ..KeptFila::default()
    };
    Library::open(&data).unwrap().keep_fila(&fila, 1).unwrap();
    let kept = || Library::open(&data).unwrap().fila().unwrap();
    let context = glib::MainContext::ref_thread_default();
    let client = bus.connect();
    let call = |interface: &str, method: &str, with: Option<glib::Variant>| {
        client.call_sync(
            Some("org.mpris.MediaPlayer2.koema-onda"),
            "/org/mpris/MediaPlayer2",
            interface,
            method,
            with.as_ref(),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            3000,
            None::<&gio::Cancellable>,
        )
    };
    let get = |name: &str| {
        let asked = ("org.mpris.MediaPlayer2.Player", name).to_variant();
        let reply = call("org.freedesktop.DBus.Properties", "Get", Some(asked)).ok()?;
        reply.child_value(0).as_variant()
    };
    let start = || {
        Running::start(
            Command::new(env!("CARGO_BIN_EXE_koema-onda"))
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .envs(barrier_env())
                .env("XDG_DATA_HOME", &data)
                .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
                .env("GDK_BACKEND", "broadway")
                .env("BROADWAY_DISPLAY", &display.display)
                .env("ONDA_AUDIO_SINK", "fakesink")
                .env("GSETTINGS_BACKEND", "memory")
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
    };
    // the place, in microseconds, of the song it is paused in
    let place = || {
        let paused = get("PlaybackStatus")?.str() == Some("Paused");
        let title = glib::VariantDict::new(get("Metadata").as_ref())
            .lookup::<String>("xesam:title")
            .ok()??;
        (paused && title == "duas").then(|| get("Position")?.get::<i64>())?
    };
    let forward = || {
        let second = (1_000_000i64,).to_variant();
        call("org.mpris.MediaPlayer2.Player", "Seek", Some(second)).unwrap();
    };

    let mut program = start();
    wait(&context, 30, "it is paused where it was", || {
        place() == Some(5_000_000)
    });
    forward();
    wait(&context, 20, "the place is written while it is open", || {
        kept().position == 6 * SECOND
    });
    program.kill().unwrap();
    program.wait().unwrap();

    let mut program = start();
    wait(&context, 30, "after it was killed", || place() == Some(6_000_000));
    forward();
    let _ = call("org.mpris.MediaPlayer2", "Quit", None);
    wait(&context, 20, "it ends", || program.try_wait().unwrap().is_some());
    let last = kept();
    assert_eq!((last.current, last.position), (Some(1), 7 * SECOND));
    assert_eq!(last.tracks.len(), 2);
}
