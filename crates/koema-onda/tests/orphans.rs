//! A test program that dies in the middle (a signal, an abort) leaves nothing alive of what its
//! tests started. `the_program_that_gets_cut` is the small program: it brings up the private
//! display, both private buses and the program itself through the real helpers, and waits. The
//! tests below start it, take the numbers of everything it started (every descendant), end it,
//! and wait for the condition: none of those processes is alive.

mod common;
// only its bus is used here
#[allow(dead_code)]
#[path = "../../onda-exclusivo/tests/reserve_support/mod.rs"]
mod reserve_support;

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use common::{die_with_parent::SpawnTied as _, *};
use glib::variant::ToVariant;

/// Where the small program writes what it started; without it, the small program does nothing.
const REPORT: &str = "ONDA_ORPHANS_REPORT";
/// The small program ends as a test run does, instead of waiting to be cut.
const RETURN: &str = "ONDA_ORPHANS_RETURN";

unsafe extern "C" {
    fn prctl(option: i32, ...) -> i32;
}

/// One process of /proc: its number and the moment it started (the pair names it for good, a
/// number can be reused), its program and its parent.
#[derive(Clone, Debug)]
struct Proc {
    pid: u32,
    started: u64,
    comm: String,
    parent: u32,
    zombie: bool,
}

fn processes() -> Vec<Proc> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse().ok()) else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue; // ended meanwhile
        };
        // "pid (comm) state ppid ... starttime": the program's name may hold spaces and brackets
        let (open, close) = (stat.find('(').unwrap(), stat.rfind(')').unwrap());
        let rest: Vec<&str> = stat[close + 1..].split_whitespace().collect();
        all.push(Proc {
            pid,
            started: rest[19].parse().unwrap(),
            comm: stat[open + 1..close].to_owned(),
            parent: rest[1].parse().unwrap(),
            zombie: rest[0] == "Z",
        });
    }
    all
}

/// Everything below `root`, children, grandchildren and so on.
fn descendants(root: u32) -> Vec<Proc> {
    let all = processes();
    let mut found = Vec::new();
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        for process in all.iter().filter(|process| process.parent == parent) {
            frontier.push(process.pid);
            found.push(process.clone());
        }
    }
    found
}

fn alive(wanted: &Proc) -> bool {
    processes()
        .iter()
        .any(|now| now.pid == wanted.pid && now.started == wanted.started && !now.zombie)
}

/// The small program. Not a test of anything when the tests below did not start it.
#[test]
fn the_program_that_gets_cut() {
    let Some(report) = std::env::var_os(REPORT).map(PathBuf::from) else {
        return;
    };
    // it is aborted on purpose: no core dump, and no crash notice on anybody's screen
    // SAFETY: PR_SET_DUMPABLE only changes a flag of this process.
    assert_eq!(unsafe { prctl(4, 0u64) }, 0);
    setup();
    std::fs::write(
        report.with_extension("root"),
        barrier_root().as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    let bus = Bus::start("orphans");
    let _reserve = reserve_support::Bus::start("orphans");
    let display = Broadway::start(50);
    let _program = Running::start(
        Command::new(env!("CARGO_BIN_EXE_koema-onda"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(barrier_env())
            .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
            .env("GDK_BACKEND", "broadway")
            .env("BROADWAY_DISPLAY", &display.display)
            .env("ONDA_AUDIO_SINK", "fakesink")
            .env("GSETTINGS_BACKEND", "memory")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    // the program leaves by itself when its bus and display go; this one never does, so only the
    // tie of the helper that starts programs can end it
    let _sleeper = Running::start(Command::new("sleep").arg("120"));
    // the program is whole once it has its name on the bus
    let connection = bus.connect();
    let deadline = Instant::now() + Duration::from_secs(40);
    while !connection
        .call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            Some(&("org.mpris.MediaPlayer2.koema-onda",).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            1000,
            None::<&gio::Cancellable>,
        )
        .unwrap()
        .get::<(bool,)>()
        .unwrap()
        .0
    {
        assert!(
            Instant::now() < deadline,
            "the program did not show up on the bus"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // the numbers, written whole: the other side reads the file once it is there
    let lines: Vec<String> = descendants(std::process::id())
        .iter()
        .map(|process| format!("{} {} {}", process.pid, process.started, process.comm))
        .collect();
    let partial = report.with_extension("partial");
    std::fs::write(&partial, lines.join("\n")).unwrap();
    std::fs::rename(&partial, &report).unwrap();
    if std::env::var_os(RETURN).is_some() {
        return;
    }
    let abort = report.with_extension("abort");
    // never for ever: if nobody cuts it, it ends by itself
    let end = Instant::now() + Duration::from_secs(120);
    while !abort.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::process::abort();
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// `SIGKILL` from outside.
    Kill,
    /// `SIGABRT` from outside.
    Signal,
    /// The program calls `std::process::abort()` itself.
    Abort,
    /// The test ends as usual.
    Return,
}

/// Starts the small program, ends it as `way` says, and asserts that nothing it started stays. Its
/// temporary folder is `folder`, this test's own. Answers its private folder.
fn dies(folder: &Path, way: Way, label: &str) -> PathBuf {
    let report = folder.join(label);
    let sockets = private_root::socket_folder();
    // the longest one of the small program, whose own words nobody would read
    private_root::assert_socket_fits(&sockets.join("run").join("broadway51.socket"));
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "the_program_that_gets_cut", "--test-threads=1"])
        .env(REPORT, &report)
        .env("TMPDIR", folder)
        .env(private_root::SOCKETS, sockets)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if way == Way::Return {
        command.env(RETURN, "1");
    }
    let mut program = Running::start(&mut command);
    let deadline = Instant::now() + Duration::from_secs(60);
    while !report.exists() {
        assert!(
            program.try_wait().unwrap().is_none() || report.exists(),
            "the small program ended before it started its services"
        );
        assert!(
            Instant::now() < deadline,
            "the small program never started its services"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let started: Vec<Proc> = std::fs::read_to_string(&report)
        .unwrap()
        .lines()
        .map(|line| {
            let mut parts = line.splitn(3, ' ');
            Proc {
                pid: parts.next().unwrap().parse().unwrap(),
                started: parts.next().unwrap().parse().unwrap(),
                comm: parts.next().unwrap().to_owned(),
                parent: 0,
                zombie: false,
            }
        })
        .collect();
    // the proof is empty if these did not come up
    for (name, count) in [
        ("dbus-daemon", 2),
        ("gtk4-broadwayd", 1),
        ("koema-onda", 1),
        ("sleep", 1),
    ] {
        let found = started.iter().filter(|process| process.comm == name).count();
        assert!(found >= count, "{name} was not started: {started:?}");
    }
    let root = PathBuf::from(std::fs::read_to_string(report.with_extension("root")).unwrap());
    assert!(root.starts_with(folder) && (way == Way::Return || root.join("alsa.conf").exists()));
    let before = started.iter().filter(|process| alive(process)).count();
    // a service that was gone before the cut would prove nothing (a normal end has its own already)
    if way != Way::Return {
        assert_eq!(before, started.len(), "not all alive before the cut: {started:?}");
    }
    match way {
        Way::Kill => program.kill().unwrap(),
        Way::Signal => {
            let sent = Command::new("kill")
                .args(["-ABRT", &program.id().to_string()])
                .status()
                .unwrap();
            assert!(sent.success());
        }
        Way::Abort => std::fs::write(report.with_extension("abort"), "").unwrap(),
        Way::Return => {}
    }
    let status = program.wait().unwrap();
    assert_eq!(status.success(), way == Way::Return, "{status:?}");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut left: Vec<&Proc>;
    while {
        left = started.iter().filter(|process| alive(process)).collect();
        !left.is_empty() && Instant::now() < deadline
    } {
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!(
        "{label}: {} processes started, {before} alive when the program ended, {} alive after",
        started.len(),
        left.len()
    );
    // the failing run does not leave them behind either: ended by number, only these
    for process in &left {
        let _ = Command::new("kill")
            .args(["-KILL", &process.pid.to_string()])
            .status();
    }
    assert!(
        left.is_empty(),
        "still alive after the program ended ({status:?}): {left:?}"
    );
    root
}

/// A normal end still ends the services in order (their folders go too), and the next test
/// program still removes the private folder that one killed by `SIGKILL` left behind.
#[test]
fn a_normal_end_ends_everything_and_removes_what_a_cut_one_left() {
    setup();
    let folder = temp();
    let left = dies(folder.path(), Way::Kill, "cut");
    assert!(
        left.exists(),
        "nothing ran at the end of a program killed that way"
    );
    let own = dies(folder.path(), Way::Return, "return");
    assert!(!left.exists(), "the folder left behind is still there: {left:?}");
    assert!(!own.exists(), "a normal end removes its own: {own:?}");
    // of the two runs nothing stays but what this test had them write and the list of GStreamer's plugins
    let stay: Vec<String> = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.starts_with("cut") && !name.starts_with("return"))
        .collect();
    assert_eq!(stay, ["onda-tests-gst-registry"]);
}

/// A folder with no lock is one being made, or of the tests of before: only an empty or an old one goes.
#[test]
fn a_folder_without_a_lock_goes_when_it_is_empty_or_a_day_old() {
    setup();
    let folder = temp();
    let at = |name: &str| folder.path().join(name);
    for name in ["onda-test-empty", "onda-test-1", "onda-test-2"] {
        std::fs::create_dir(at(name)).unwrap();
    }
    for name in ["onda-test-1", "onda-test-2"] {
        std::fs::write(at(name).join("alsa.conf"), "").unwrap();
    }
    let two_days_ago = std::time::SystemTime::now() - Duration::from_secs(2 * 86_400);
    std::fs::File::open(at("onda-test-2"))
        .unwrap()
        .set_modified(two_days_ago)
        .unwrap();
    let swept = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_run_that_sweeps"])
        .env("TMPDIR", folder.path())
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(swept.success());
    assert!(!at("onda-test-empty").exists() && !at("onda-test-2").exists());
    assert!(at("onda-test-1").exists(), "it may be of a run that is alive");
}

/// A run that only starts, and so removes the folders nobody uses. The test below runs it apart.
#[test]
fn the_run_that_sweeps() {
    setup();
}

/// Two runs may share the temporary folder and not see each other's processes (one of them in a pid
/// namespace of its own): the folder of a run that is alive stays.
#[test]
fn a_folder_in_use_stays_when_the_run_that_sweeps_cannot_see_its_process() {
    setup();
    let apart = |program: &Path, args: &[&str]| {
        Command::new("bwrap")
            .args([
                "--dev-bind",
                "/",
                "/",
                "--unshare-pid",
                "--proc",
                "/proc",
                "--die-with-parent",
                "--",
            ])
            .arg(program)
            .args(args)
            // where this run made its folder, not the temporary folder inside it
            .env("TMPDIR", barrier_root().parent().unwrap())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    if !apart(Path::new("true"), &[]) {
        eprintln!("not tested: bwrap cannot make a pid namespace here");
        return;
    }
    assert!(apart(
        &std::env::current_exe().unwrap(),
        &["--exact", "the_run_that_sweeps"]
    ));
    assert!(
        barrier_root().join("alsa.conf").exists(),
        "the folder of this run, which is alive, was removed"
    );
}

#[test]
fn nothing_outlives_the_program_killed_by_sigkill() {
    setup();
    dies(temp().path(), Way::Kill, "sigkill");
}

#[test]
fn nothing_outlives_the_program_killed_by_sigabrt() {
    setup();
    dies(temp().path(), Way::Signal, "sigabrt");
}

#[test]
fn nothing_outlives_the_program_that_aborts_itself() {
    setup();
    dies(temp().path(), Way::Abort, "abort");
}

/// The helper creates every child from a thread of its own that does not end: what a test starts
/// stays up when the thread that asked for it is gone.
#[test]
fn a_tied_child_outlives_the_thread_that_asked_for_it() {
    setup();
    let mut child = std::thread::spawn(|| Command::new("sleep").arg("60").spawn_tied().unwrap())
        .join()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let gone = child.try_wait().unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert!(gone.is_none(), "gone with the thread that asked for it: {gone:?}");
}
