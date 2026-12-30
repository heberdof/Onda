//! The whole program, run as a child of the test, with the exclusive mode: on a private bus, a private
//! display of GTK's own, the barrier of the tests, and a device of ALSA's `file` kind that writes what
//! it is given to a file of the test (it is the only device the private ALSA configuration has: no
//! `default`, no card of this machine). The shared sink is `fdsink`, whose output is the program's
//! standard output, which the test keeps in a file: what the shared mode would have played shows there.

mod common;

use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use common::*;

/// 16-bit stereo, both channels equal: what the device receives for `samples`.
fn bytes_of(samples: &[i16]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|s| {
            let b = s.to_le_bytes();
            [b[0], b[1], b[0], b[1]]
        })
        .collect()
}

/// A file device of the private ALSA configuration, named `name`, that writes to `file`.
fn add_file_device(name: &str, file: &Path) {
    use std::io::Write;
    let mut conf = std::fs::OpenOptions::new()
        .append(true)
        .open(barrier_root().join("alsa.conf"))
        .unwrap();
    writeln!(
        conf,
        "pcm.{name} {{ type file\n slave.pcm \"test_null\"\n file \"{}\"\n format raw }}",
        file.display()
    )
    .unwrap();
}

struct Run {
    bus: Bus,
    _display: Broadway,
    _child: Running,
    shared: std::path::PathBuf,
}

/// Starts the program with `file` to play, the shared sink going to standard output (kept in a file),
/// and a configuration folder of its own whose Onda file names `device` (none: no file at all). The
/// program clicks its own button and the warning's "Continuar" (the test's own way in).
fn start(number: u32, tag: &str, file: &Path, dir: &Path, device: Option<&str>) -> Run {
    run(number, tag, file, dir, device, true)
}

/// The same, and only with `click` does it click.
fn run(number: u32, tag: &str, file: &Path, dir: &Path, device: Option<&str>, click: bool) -> Run {
    let config_home = dir.join(format!("{tag}-config"));
    std::fs::create_dir_all(config_home.join("onda")).unwrap();
    if let Some(device) = device {
        std::fs::write(
            config_home.join("onda").join("config.toml"),
            format!("[exclusive]\ndevice = \"{device}\"\n"),
        )
        .unwrap();
    }
    let bus = Bus::start(tag);
    let display = Broadway::start(number);
    let shared = dir.join(format!("{tag}-shared.raw"));
    let mut command = Command::new(env!("CARGO_BIN_EXE_koema-onda"));
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .envs(barrier_env())
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .env("GDK_BACKEND", "broadway")
        .env("BROADWAY_DISPLAY", &display.display)
        .env("ONDA_AUDIO_SINK", "fdsink")
        .env("GSETTINGS_BACKEND", "memory")
        .env("XDG_CONFIG_HOME", &config_home)
        .envs(click.then_some(("ONDA_TEST_CLICK_EXCLUSIVE", "1")))
        .arg(file)
        .stdout(std::fs::File::create(&shared).unwrap())
        .stderr(Stdio::null());
    Run {
        _child: Running::start(&mut command),
        bus,
        _display: display,
        shared,
    }
}

/// Waits until `path` holds `size` bytes (or fails after half a minute).
fn wait_for_size(path: &Path, size: usize, what: &str) {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let len = std::fs::metadata(path).map(|m| m.len() as usize).unwrap_or(0);
        if len >= size {
            return;
        }
        assert!(
            Instant::now() < end,
            "timed out waiting for {what}: {len} of {size} bytes"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn tone(dir: &Path, name: &str) -> (std::path::PathBuf, Vec<i16>) {
    let samples: Vec<i16> = (0..44100 * 2)
        .map(|at: u32| (((at % 200) as i32 - 100) * 70) as i16)
        .collect();
    let path = dir.join(name);
    write_wav(&path, 44100, &samples);
    (path, samples)
}

#[test]
fn the_bytes_that_reach_the_device_are_the_samples_of_the_file_and_the_shared_sink_gets_nothing() {
    setup();
    let dir = temp();
    let (file, samples) = tone(dir.path(), "tom.wav");
    let expected = bytes_of(&samples);
    let out = path_in(&dir, "device.raw");
    add_file_device("onda_capture", &out);

    // the device named in Onda's own file
    let run = start(61, "by-file", &file, dir.path(), Some("onda_capture"));
    wait_for_size(&out, expected.len(), "the device to get the whole file");
    // the end of the track: the device is drained and closed, and the file is whole
    std::thread::sleep(Duration::from_millis(1500));
    let got = std::fs::read(&out).unwrap();
    assert_eq!(got.len(), expected.len(), "no more and no less than the file has");
    assert!(
        got == expected,
        "every sample reached the device with the value it has in the file"
    );
    assert_eq!(
        std::fs::metadata(&run.shared).unwrap().len(),
        0,
        "the shared sink received nothing for the track"
    );
    drop(run);
}

/// The program is paused over its own MPRIS name on the private bus while it plays a long track, told
/// to go to 3 s, and goes on: the file the device wrote is the track from its start up to the pause,
/// then the track from frame 132300 to its end, bit for bit, and nothing else.
#[test]
fn a_seek_in_the_middle_leaves_the_device_with_the_file_from_that_frame_bit_for_bit() {
    use glib::variant::ToVariant;
    setup();
    let dir = temp();
    const FRAMES: usize = 44100 * 150;
    let samples: Vec<i16> = (0..FRAMES as u32)
        .map(|at| ((at % 4001) as i32 * 7 - 14000) as i16)
        .collect();
    let file = path_in(&dir, "longo.wav");
    write_wav(&file, 44100, &samples);
    let expected = bytes_of(&samples);
    drop(samples);
    let out = path_in(&dir, "device.raw");
    add_file_device("onda_seek", &out);
    let run = start(65, "seeks", &file, dir.path(), Some("onda_seek"));
    let client = run.bus.connect();
    let call = |method: &str, args: Option<glib::Variant>| {
        client.call_sync(
            Some(koema_onda::mpris::BUS_NAME),
            koema_onda::mpris::PATH,
            if method == "Get" {
                koema_onda::mpris::PROPERTIES
            } else {
                koema_onda::mpris::PLAYER
            },
            method,
            args.as_ref(),
            None,
            gio::DBusCallFlags::NONE,
            3000,
            None::<&gio::Cancellable>,
        )
    };
    let property = |name: &str| {
        call("Get", Some((koema_onda::mpris::PLAYER, name).to_variant()))
            .ok()
            .and_then(|reply| reply.child_value(0).as_variant())
    };
    // the position is the frames the device has taken; the track is long, so it is still playing
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let playing = property("PlaybackStatus").and_then(|v| v.get::<String>()) == Some("Playing".into());
        if playing
            && property("Position")
                .and_then(|v| v.get::<i64>())
                .is_some_and(|p| p > 500_000)
        {
            break;
        }
        assert!(Instant::now() < end, "it never played");
        std::thread::sleep(Duration::from_millis(5));
    }
    call("Pause", None).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let stopped_at = property("Position").and_then(|v| v.get::<i64>()).unwrap();
    assert!(
        (500_000..FRAMES as i64 * 1_000_000 / 44100 - 5_000_000).contains(&stopped_at),
        "paused in the middle of the track: {stopped_at} us"
    );
    assert_eq!(property("CanSeek").and_then(|v| v.get::<bool>()), Some(true));
    let metadata = property("Metadata").unwrap();
    let id = glib::VariantDict::new(Some(&metadata))
        .lookup_value("mpris:trackid", None)
        .unwrap();
    let path = glib::variant::ObjectPath::try_from(id.str().unwrap().to_owned()).unwrap();
    call("SetPosition", Some((path, 3_000_000i64).to_variant())).unwrap();
    assert_eq!(property("Position").and_then(|v| v.get::<i64>()), Some(3_000_000));
    call("Play", None).unwrap();
    let after = FRAMES - 132300;
    // the end of the track: the device is drained and closed, and the file is whole
    let end = Instant::now() + Duration::from_secs(60);
    let mut last = 0;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let len = std::fs::metadata(&out).map(|m| m.len() as usize).unwrap_or(0);
        if len >= after * 4 && len == last {
            break;
        }
        last = len;
        assert!(Instant::now() < end, "the device never got the end of the track");
    }
    // the pause gave the device back, and going on opened it again (the device file starts over)
    let got = std::fs::read(&out).unwrap();
    assert!(
        got[..] == expected[132300 * 4..],
        "after the seek, the samples of the file from frame 132300 to its end, nothing else"
    );
    assert_eq!(
        std::fs::metadata(&run.shared).unwrap().len(),
        0,
        "the shared sink got nothing"
    );
}

#[test]
fn with_no_device_named_the_program_plays_in_the_shared_mode_and_opens_no_device() {
    setup();
    let dir = temp();
    let (file, _) = tone(dir.path(), "tom.wav");
    let never = path_in(&dir, "never.raw");
    // a device exists in the private configuration, but nobody names it: it must stay unopened
    add_file_device("onda_never", &never);
    let run = start(63, "nothing-named", &file, dir.path(), None);
    // the shared sink gets the sound: the track played where it always did
    wait_for_size(&run.shared, 100_000, "the shared sink to get the sound");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!never.exists(), "no device was opened: nobody named one");
    drop(run);
}

/// The shared mode is the one of every day; the exclusive one is asked for each time, whatever it was left in.
#[test]
fn left_in_the_exclusive_mode_the_program_opens_again_in_the_shared_one_with_all_else_as_it_was() {
    use glib::variant::ToVariant;
    use koema_onda::mpris::{BUS_NAME, PATH, PLAYER, PROPERTIES};
    setup();
    let dir = temp();
    let (file, samples) = tone(dir.path(), "tom.wav");
    let out = path_in(&dir, "left.raw");
    add_file_device("onda_left", &out);
    let ask = |run: &Run, name: &str, set: Option<glib::Variant>| {
        let (method, args) = match set {
            Some(value) => ("Set", (PLAYER, name, value).to_variant()),
            None => ("Get", (PLAYER, name).to_variant()),
        };
        let answer = run.bus.connect().call_sync(
            Some(BUS_NAME),
            PATH,
            PROPERTIES,
            method,
            Some(&args),
            None,
            gtk4::gio::DBusCallFlags::NONE,
            5000,
            gtk4::gio::Cancellable::NONE,
        );
        answer
            .unwrap()
            .try_child_value(0)
            .and_then(|value| value.as_variant())
    };

    let left = run(67, "left", &file, dir.path(), Some("onda_left"), true);
    wait_for_size(&out, 100_000, "the device to get the sound");
    ask(&left, "LoopStatus", Some("Playlist".to_variant()));
    ask(&left, "Shuffle", Some(true.to_variant()));
    drop(left);
    let config = dir.path().join("left-config/onda/config.toml");
    let kept = std::fs::read_to_string(&config).unwrap();
    assert!(kept.contains("onda_left"), "the device is kept: {kept}");
    std::fs::remove_file(&out).unwrap();

    let again = run(68, "left", &file, dir.path(), None, false);
    wait_for_size(
        &again.shared,
        samples.len() * 4,
        "the shared sink to get the sound",
    );
    assert!(!out.exists(), "the device was not opened");
    let is = |name, value: glib::Variant| assert_eq!(ask(&again, name, None), Some(value), "{name}");
    is("LoopStatus", "Playlist".to_variant());
    is("Shuffle", true.to_variant());
    assert_eq!(std::fs::read_to_string(&config).unwrap(), kept);
}
