//! The program itself, run as a child of the test: on a private bus and a private display of GTK's
//! own, with a sink that drops the sound and the barrier of the tests. One instance: opening a file
//! with it already open plays in the same window.

mod common;

use std::{
    process::{Command, Stdio},
    time::Duration,
};

use common::*;
use glib::{VariantDict, variant::ToVariant};
use koema_onda::library::State;

fn start(bus: &Bus, display: &Broadway, files: &[&std::path::Path]) -> Running {
    start_with(bus, display, "fakesink", files)
}

fn start_with(bus: &Bus, display: &Broadway, sink: &str, files: &[&std::path::Path]) -> Running {
    start_logging(bus, display, sink, files, Stdio::null())
}

/// Starts the program with what it says on its error output going to `errors`.
fn start_logging(
    bus: &Bus,
    display: &Broadway,
    sink: &str,
    files: &[&std::path::Path],
    errors: Stdio,
) -> Running {
    Running::start(&mut command(bus, display, sink, files, errors))
}

fn command(bus: &Bus, display: &Broadway, sink: &str, files: &[&std::path::Path], errors: Stdio) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_koema-onda"));
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .envs(barrier_env())
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .env("GDK_BACKEND", "broadway")
        .env("BROADWAY_DISPLAY", &display.display)
        .env("ONDA_AUDIO_SINK", sink)
        .env("GSETTINGS_BACKEND", "memory")
        .args(files)
        .stdout(Stdio::null())
        .stderr(errors);
    command
}

#[test]
fn a_second_start_with_a_file_plays_it_in_the_window_that_is_open() {
    // a main context of its own: the tests run side by side
    glib::MainContext::new()
        .with_thread_default(run_a_second_start_with_a_file_plays_it_in_the_window_that_is_open)
        .unwrap();
}

fn run_a_second_start_with_a_file_plays_it_in_the_window_that_is_open() {
    setup();
    let bus = Bus::start("program");
    let display = Broadway::start(33);
    let dir = temp();
    let (a, b) = (path_in(&dir, "uma.wav"), path_in(&dir, "duas.wav"));
    write_wav(&a, 44100, &vec![300; 44100 * 20]);
    write_wav(&b, 44100, &vec![-300; 44100 * 20]);
    let client = bus.connect();
    let context = glib::MainContext::ref_thread_default();
    // What the program says is heard as it is said, not looked up: on a sink that does not wait for
    // the clock a short file is over in a moment, the Fila ends and goes back to its first track, and
    // a title looked up now and then misses the second file altogether.
    let heard: std::rc::Rc<std::cell::RefCell<Heard>> = Default::default();
    listen(&client, heard.clone());
    // what each start says on its error output is kept, to be shown if the test fails
    let log = |name: &str| std::fs::File::create(path_in(&dir, name)).unwrap();
    let said = |name: &str| std::fs::read_to_string(path_in(&dir, name)).unwrap_or_default();
    let began = std::time::Instant::now();
    let mut first = start_logging(&bus, &display, "fakesink", &[&a], log("first.err").into());
    wait_saying(
        &context,
        30,
        || heard.borrow().titles.iter().any(|t| t == "uma"),
        || {
            format!(
                "the first start did not play its file; it said {:?}",
                said("first.err")
            )
        },
    );
    let first_played_at = began.elapsed();
    let mut second = start_logging(&bus, &display, "fakesink", &[&b], log("second.err").into());
    let mut second_left_at = None;
    wait_saying(
        &context,
        30,
        || {
            if second_left_at.is_none() && second.try_wait().unwrap().is_some() {
                second_left_at = Some(began.elapsed());
            }
            heard.borrow().titles.iter().any(|t| t == "duas")
        },
        || {
            format!(
                "the second file did not play in the same window; heard {:?} and {:?}; the first played at \
                 {first_played_at:?}, now {:?}; first said {:?}; second said {:?}",
                heard.borrow().titles,
                heard.borrow().statuses,
                began.elapsed(),
                said("first.err"),
                said("second.err")
            )
        },
    );
    // the second start handed its file over and left
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while second.try_wait().unwrap().is_none() {
        assert!(std::time::Instant::now() < end, "the second start did not leave");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        first.try_wait().unwrap().is_none(),
        "the first one is still the program"
    );
    let owners = context
        .block_on(client.call_future(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "ListNames",
            None,
            None,
            gio::DBusCallFlags::NONE,
            2000,
        ))
        .unwrap();
    let (names,) = owners.get::<(Vec<String>,)>().unwrap();
    assert_eq!(
        names
            .iter()
            .filter(|n| n.starts_with("org.mpris.MediaPlayer2."))
            .count(),
        1
    );
    // the program's own end: asked through the bus, as a media widget or a window manager would
    quit(&context, &client, &mut first, &path_in(&dir, "first.err"));
}

/// Runs `context` until `done`, or panics with `explain` after `seconds`.
fn wait_saying(
    context: &glib::MainContext,
    seconds: u64,
    mut done: impl FnMut() -> bool,
    explain: impl Fn() -> String,
) {
    let end = std::time::Instant::now() + Duration::from_secs(seconds);
    while !done() {
        assert!(std::time::Instant::now() < end, "{}", explain());
        pump(context, 20);
    }
}

/// How long the program may take to answer: a desktop calls a window that is silent for about five seconds a stuck one.
const ANSWERS_IN_MS: i32 = 3000;

/// Asks the program to end, as a media widget would, and waits until it did; `log` is what it says on its error output.
/// The call is made again only while the bus has nobody by that name yet, never because the answer is late: the program
/// obeys a late one too and leaves the bus, and from then on every call finds nobody.
fn quit(
    context: &glib::MainContext,
    client: &gio::DBusConnection,
    program: &mut Running,
    log: &std::path::Path,
) {
    let end = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let asked = client.call_future(
            Some(koema_onda::mpris::BUS_NAME),
            koema_onda::mpris::PATH,
            "org.mpris.MediaPlayer2",
            "Quit",
            None,
            None,
            gio::DBusCallFlags::NONE,
            ANSWERS_IN_MS,
        );
        match context.block_on(asked) {
            Ok(_) => break,
            Err(error) => assert!(
                error.matches(gio::DBusError::ServiceUnknown) && std::time::Instant::now() < end,
                "the program does not answer: {error}; it is {:?} and said {:?}",
                program.try_wait(),
                std::fs::read_to_string(log)
            ),
        }
        pump(context, 20);
    }
    wait(context, 5, "the program ends", || {
        program.try_wait().unwrap().is_some()
    });
}

/// What the program says on the bus about its player, from the first start on.
#[derive(Default)]
struct Heard {
    statuses: Vec<String>,
    titles: Vec<String>,
}

fn listen(client: &gio::DBusConnection, into: std::rc::Rc<std::cell::RefCell<Heard>>) {
    let subscription = client.subscribe_to_signal(
        None,
        Some("org.freedesktop.DBus.Properties"),
        Some("PropertiesChanged"),
        Some("/org/mpris/MediaPlayer2"),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            let changed = VariantDict::new(Some(&signal.parameters.child_value(1)));
            let mut heard = into.borrow_mut();
            if let Some(status) = changed.lookup::<String>("PlaybackStatus").ok().flatten() {
                heard.statuses.push(status);
            }
            if let Some(meta) = changed.lookup_value("Metadata", None)
                && let Some(title) = VariantDict::new(Some(&meta))
                    .lookup::<String>("xesam:title")
                    .ok()
                    .flatten()
            {
                heard.titles.push(title);
            }
        },
    );
    std::mem::forget(subscription);
}

#[test]
fn the_sound_goes_to_the_sink_the_variable_names_and_the_program_really_plays() {
    // a main context of its own: the tests run side by side
    glib::MainContext::new()
        .with_thread_default(run_the_sound_goes_to_the_sink_the_variable_names_and_the_program_really_plays)
        .unwrap();
}

fn run_the_sound_goes_to_the_sink_the_variable_names_and_the_program_really_plays() {
    setup();
    let bus = Bus::start("sink");
    let display = Broadway::start(34);
    let dir = temp();
    let (a, b) = (path_in(&dir, "a.wav"), path_in(&dir, "b.wav"));
    write_wav(&a, 44100, &vec![300; 44100 * 2]);
    write_wav(&b, 44100, &vec![-300; 44100 * 2]);
    let client = bus.connect();
    let context = glib::MainContext::ref_thread_default();
    let heard: std::rc::Rc<std::cell::RefCell<Heard>> = Default::default();
    listen(&client, heard.clone());
    let mut program = start(&bus, &display, &[&a, &b]);
    // played to the end through the named sink: it was Playing, it went through the second
    // track, and it Stopped with the Fila back at its first track, which still plays
    wait_saying(
        &context,
        40,
        || {
            let heard = heard.borrow();
            let playing = heard.statuses.iter().position(|s| s == "Playing");
            playing.is_some_and(|at| heard.statuses[at..].iter().any(|s| s == "Stopped"))
                && heard.titles.iter().any(|t| t == "b")
        },
        || {
            let heard = heard.borrow();
            format!(
                "the Fila did not play to its end; heard statuses {:?} and titles {:?}",
                heard.statuses, heard.titles
            )
        },
    );
    let reply = context
        .block_on(client.call_future(
            Some("org.mpris.MediaPlayer2.koema-onda"),
            "/org/mpris/MediaPlayer2",
            "org.freedesktop.DBus.Properties",
            "GetAll",
            Some(&("org.mpris.MediaPlayer2.Player",).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            2000,
        ))
        .unwrap();
    let all = VariantDict::new(Some(&reply.child_value(0)));
    assert_eq!(
        all.lookup::<String>("PlaybackStatus").unwrap().unwrap(),
        "Stopped"
    );
    // a track that failed to play is marked and left out of the Fila's order: nothing failed
    assert_eq!(
        all.lookup::<bool>("CanPlay").unwrap(),
        Some(true),
        "no track failed"
    );
    let meta = all.lookup_value("Metadata", None).unwrap();
    assert_eq!(
        VariantDict::new(Some(&meta))
            .lookup::<String>("xesam:title")
            .unwrap()
            .unwrap(),
        "a"
    );
    let _ = program.kill();
    let _ = program.wait();
}

#[test]
fn a_sink_that_cannot_be_made_is_an_error_and_never_the_systems_sink() {
    // a main context of its own: the tests run side by side
    glib::MainContext::new()
        .with_thread_default(run_a_sink_that_cannot_be_made_is_an_error_and_never_the_systems_sink)
        .unwrap();
}

/// What each thread of the process and of its children does: its name, its state and the processor time it had (the
/// fields of `/proc/<pid>/stat`, in hundredths of a second), and where in the system it waits.
fn doing(pid: u32) -> String {
    let mut said = String::new();
    for thread in std::fs::read_dir(format!("/proc/{pid}/task"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let read = |name| std::fs::read_to_string(thread.path().join(name)).unwrap_or_default();
        let stat = read("stat");
        let (name, rest) = stat.rsplit_once(") ").unwrap_or_default();
        let field = |n: usize| rest.split(' ').nth(n).unwrap_or_default();
        said += &format!(
            "{name}) {} user {} system {} in {}\n",
            field(0),
            field(11),
            field(12),
            read("wchan")
        );
        for child in read("children").split_whitespace() {
            said += &doing(child.parse().unwrap());
        }
    }
    said
}

fn run_a_sink_that_cannot_be_made_is_an_error_and_never_the_systems_sink() {
    setup();
    let bus = Bus::start("nosink");
    let display = Broadway::start(35);
    let dir = temp();
    let a = path_in(&dir, "a.wav");
    write_wav(&a, 44100, &vec![300; 4410]);
    // a file and not a pipe: a helper of the program would hold the pipe open after it
    let log = path_in(&dir, "errors");
    let mut command = Command::new(env!("CARGO_BIN_EXE_koema-onda"));
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .envs(barrier_env())
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .env("GDK_BACKEND", "broadway")
        .env("BROADWAY_DISPLAY", &display.display)
        .env("GSETTINGS_BACKEND", "memory")
        .env("ONDA_AUDIO_SINK", "no-such-sink-element")
        .arg(&a)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap());
    let mut child = Running::start(&mut command);
    let begun = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if begun.elapsed() > Duration::from_secs(20) {
            panic!(
                "after {:?} the program went on with a sink that does not exist; it said {:?}; it was at:\n{}",
                begun.elapsed(),
                std::fs::read_to_string(&log),
                doing(child.id())
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(!status.success(), "it ends with a failure");
    let said = std::fs::read_to_string(&log).unwrap();
    assert!(said.contains("no-such-sink-element"), "it says which one: {said}");
}

#[test]
fn the_named_sink_is_the_one_used_a_sink_that_fails_makes_the_tracks_fail() {
    // a main context of its own: the tests run side by side
    glib::MainContext::new()
        .with_thread_default(run_the_named_sink_is_the_one_used_a_sink_that_fails_makes_the_tracks_fail)
        .unwrap();
}

fn run_the_named_sink_is_the_one_used_a_sink_that_fails_makes_the_tracks_fail() {
    // The system's own sink would have played the two files here (nothing real is there to stop it
    // from picking a quiet one), so what tells the variable is read is a named sink that cannot
    // open: `alsasink` finds no device in the private ALSA configuration, and every track fails.
    setup();
    let bus = Bus::start("alsa");
    let display = Broadway::start(36);
    let dir = temp();
    let (a, b) = (path_in(&dir, "a.wav"), path_in(&dir, "b.wav"));
    write_wav(&a, 44100, &vec![300; 44100 * 2]);
    write_wav(&b, 44100, &vec![-300; 44100 * 2]);
    let client = bus.connect();
    let context = glib::MainContext::ref_thread_default();
    let heard: std::rc::Rc<std::cell::RefCell<Heard>> = Default::default();
    listen(&client, heard.clone());
    let mut program = start_with(&bus, &display, "alsasink", &[&a, &b]);
    wait(&context, 40, "the Fila ended", || {
        let heard = heard.borrow();
        let playing = heard.statuses.iter().position(|s| s == "Playing");
        playing.is_some_and(|at| heard.statuses[at..].iter().any(|s| s == "Stopped"))
    });
    let reply = context
        .block_on(client.call_future(
            Some("org.mpris.MediaPlayer2.koema-onda"),
            "/org/mpris/MediaPlayer2",
            "org.freedesktop.DBus.Properties",
            "GetAll",
            Some(&("org.mpris.MediaPlayer2.Player",).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            2000,
        ))
        .unwrap();
    let all = VariantDict::new(Some(&reply.child_value(0)));
    assert_eq!(
        all.lookup::<bool>("CanPlay").unwrap(),
        Some(false),
        "every track failed on the named sink"
    );
    assert_eq!(all.lookup_value("Metadata", None).unwrap().n_children(), 0);
    let _ = program.kill();
    let _ = program.wait();
}

#[test]
fn repeat_and_shuffle_come_back_as_the_person_left_them_when_the_program_is_opened_again() {
    // a main context of its own: the tests run side by side
    glib::MainContext::new()
        .with_thread_default(run_repeat_and_shuffle_come_back)
        .unwrap();
}

fn run_repeat_and_shuffle_come_back() {
    use koema_onda::{
        config::Playback,
        mpris::{BUS_NAME, PATH, PLAYER, PROPERTIES},
        player::Repeat,
    };
    setup();
    let bus = Bus::start("playback");
    let display = Broadway::start(76);
    // the program's own settings folder, apart from the other tests of this binary
    let home = temp();
    let file = home.path().join("onda").join("config.toml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[playback]\nrepeat = \"queue\"\nshuffle = true\n").unwrap();
    let client = bus.connect();
    let context = glib::MainContext::ref_thread_default();
    let all = || -> Option<VariantDict> {
        let reply = context
            .block_on(client.call_future(
                Some(BUS_NAME),
                PATH,
                PROPERTIES,
                "GetAll",
                Some(&(PLAYER,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                1000,
            ))
            .ok()?;
        Some(VariantDict::new(Some(&reply.child_value(0))))
    };
    let run = || {
        Running::start(
            &mut Command::new(env!("CARGO_BIN_EXE_koema-onda"))
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .envs(barrier_env())
                .env("XDG_CONFIG_HOME", home.path())
                .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
                .env("GDK_BACKEND", "broadway")
                .env("BROADWAY_DISPLAY", &display.display)
                .env("ONDA_AUDIO_SINK", "fakesink")
                .env("GSETTINGS_BACKEND", "memory")
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
    };
    let mut program = run();
    wait_saying(
        &context,
        40,
        || all().is_some(),
        || "the program did not show up on the bus".to_owned(),
    );
    let state = all().unwrap();
    assert_eq!(state.lookup::<String>("LoopStatus").unwrap().unwrap(), "Playlist");
    assert_eq!(state.lookup::<bool>("Shuffle").unwrap(), Some(true));
    // the person changes both (here by the bus, which is what the desktop's widget does)
    for (name, value) in [
        ("LoopStatus", "Track".to_variant()),
        ("Shuffle", false.to_variant()),
    ] {
        context
            .block_on(client.call_future(
                Some(BUS_NAME),
                PATH,
                PROPERTIES,
                "Set",
                Some(&(PLAYER, name, value).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                2000,
            ))
            .unwrap();
    }
    assert_eq!(
        Playback::read(home.path()),
        Playback {
            repeat: Repeat::Track,
            shuffle: false
        },
        "written in the program's own file"
    );
    let _ = program.kill();
    let _ = program.wait();
    // opened again: as they were left
    let mut program = run();
    wait_saying(
        &context,
        40,
        || all().is_some(),
        || "the second start did not show up".to_owned(),
    );
    let state = all().unwrap();
    assert_eq!(state.lookup::<String>("LoopStatus").unwrap().unwrap(), "Track");
    assert_eq!(state.lookup::<bool>("Shuffle").unwrap(), Some(false));
    let _ = program.kill();
    let _ = program.wait();
}

#[test]
fn a_list_that_does_not_answer_does_not_keep_the_program_from_ending() {
    glib::MainContext::new()
        .with_thread_default(run_a_list_that_does_not_answer_does_not_keep_the_program_from_ending)
        .unwrap();
}

fn run_a_list_that_does_not_answer_does_not_keep_the_program_from_ending() {
    setup();
    let bus = Bus::start("stuck");
    let display = Broadway::start(107);
    let dir = temp();
    write_wav(&path_in(&dir, "uma.wav"), 44100, &[300; 441]);
    let list = path_in(&dir, "parada.m3u");
    std::fs::write(&list, "uma.wav\n").unwrap();
    let held = Held::new(&list);
    let client = bus.connect();
    let context = glib::MainContext::ref_thread_default();
    let log = path_in(&dir, "said.err");
    let errors = std::fs::File::create(&log).unwrap();
    let mut program = start_logging(&bus, &display, "fakesink", &[&list], errors.into());
    wait(&context, 30, "the list is being read", || held.is_waited_for());
    // it answers while it waits, and ends when asked
    quit(&context, &client, &mut program, &log);
    assert!(program.wait().unwrap().success());
    assert!(held.is_waited_for(), "the list never answered");
}

/// The build of the AppImage asks the program which SQLite it runs with.
#[test]
fn the_version_says_which_sqlite_is_in_use() {
    setup();
    let said = std::process::Command::new(env!("CARGO_BIN_EXE_koema-onda"))
        .arg("--version")
        .env_clear()
        .envs(barrier_env())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(said.stdout).unwrap(),
        format!(
            "koema-onda {}\nSQLite {}\n",
            env!("CARGO_PKG_VERSION"),
            rusqlite::version()
        )
    );
}

/// The library is the program's own from its start: it reads the folder of music that the system names, keeps what it
/// finds in the person's data folder, and leaves no mark on the file it was at when it ends.
#[test]
fn the_folder_of_music_is_read_into_the_library_until_the_program_ends() {
    glib::MainContext::new()
        .with_thread_default(run_the_folder_of_music_is_read_into_the_library_until_the_program_ends)
        .unwrap();
}

fn run_the_folder_of_music_is_read_into_the_library_until_the_program_ends() {
    setup();
    let bus = Bus::start("library");
    let display = Broadway::start(37);
    let person = temp();
    let at = |name: &str| person.path().join(name);
    let (home, data, config) = (at("home"), at("data"), at("config"));
    for folder in [home.join("Minhas músicas"), home.join("Vídeos"), config.clone()] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let folders = "XDG_MUSIC_DIR=\"$HOME/Minhas músicas\"\nXDG_VIDEOS_DIR=\"$HOME/Vídeos\"\n";
    std::fs::write(config.join("user-dirs.dirs"), folders).unwrap();
    for song in 0..200 {
        write_wav(
            &home.join(format!("Minhas músicas/{song:03}.wav")),
            44100,
            &[300; 4410],
        );
    }
    write_wav(&home.join("fora.wav"), 44100, &[300; 4410]);
    let client = bus.connect();
    let context = glib::MainContext::ref_thread_default();
    let log = at("said.err");
    let errors = std::fs::File::create(&log).unwrap();
    let mut program = Running::start(
        command(&bus, &display, "fakesink", &[], errors.into())
            .env("HOME", &home)
            .env("XDG_DATA_HOME", &data)
            .env("XDG_CONFIG_HOME", &config),
    );
    let library = koema_onda::library::dir(&data).join("library.db");
    let found = || {
        let db = rusqlite::Connection::open_with_flags(&library, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
        let count = db.query_row("SELECT count(*) FROM tracks", [], |row| row.get::<_, i64>(0));
        count.ok()
    };
    wait(&context, 30, "songs come to the library", || {
        found().is_some_and(|songs| songs > 2)
    });
    quit(&context, &client, &mut program, &log);
    assert!(program.wait().unwrap().success());
    let library = koema_onda::library::Library::open(&data).unwrap();
    let known = library.known().unwrap();
    assert!(
        (3..200).contains(&known.len()),
        "it ended in the middle: {}",
        known.len()
    );
    let marked: Vec<_> = known
        .iter()
        .filter(|known| known.state == State::Reading)
        .collect();
    assert!(marked.is_empty(), "{marked:?}");
    let music = home.join("Minhas músicas");
    assert!(known.iter().all(|known| known.file.path.starts_with(&music)));
}
