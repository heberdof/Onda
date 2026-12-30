//! Another program asks Onda, over the bus, to open a file: the whole program, run as a child of the test, so through
//! what `app.rs` ties to the bus. On a private bus, a private display of GTK's own and a sink that plays nothing.

mod common;

use std::process::{Command, Stdio};

use common::*;
use gio::prelude::FileExt;
use glib::{VariantDict, variant::ToVariant};
use koema_onda::mpris;

#[test]
fn a_file_asked_for_on_the_bus_opens_in_the_program() {
    setup();
    let bus = Bus::start("open-uri");
    let display = Broadway::start(180);
    let dir = temp();
    let song = path_in(&dir, "pedida.wav");
    write_wav(&song, 44100, &vec![300; 44100 * 5]);
    let mut command = Command::new(env!("CARGO_BIN_EXE_koema-onda"));
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .envs(barrier_env())
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .env("GDK_BACKEND", "broadway")
        .env("BROADWAY_DISPLAY", &display.display)
        .env("ONDA_AUDIO_SINK", "fakesink")
        .env("GSETTINGS_BACKEND", "memory")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _program = Running::start(&mut command);
    let client = bus.connect();
    let context = glib::MainContext::default();
    let ask = |interface: &str, method: &str, args: glib::Variant| {
        context.block_on(client.call_future(
            Some(mpris::BUS_NAME),
            mpris::PATH,
            interface,
            method,
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            10_000,
        ))
    };
    let title = || {
        let reply = ask(mpris::PROPERTIES, "Get", (mpris::PLAYER, "Metadata").to_variant()).ok()?;
        let metadata = VariantDict::new(Some(&reply.child_value(0).as_variant()?));
        metadata.lookup::<String>("xesam:title").ok()?
    };
    wait(&context, 30, "the program is on the bus", || {
        ask(mpris::PROPERTIES, "Get", (mpris::PLAYER, "Metadata").to_variant()).is_ok()
    });
    assert_eq!(title(), None, "nothing is open yet");
    let uri = gio::File::for_path(&song).uri();
    ask(mpris::PLAYER, "OpenUri", (uri.as_str(),).to_variant()).unwrap();
    wait(&context, 20, "the file asked for is open", || {
        title().as_deref() == Some("pedida")
    });
}
