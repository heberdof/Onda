//! The library follows its folders while Onda is open. A home and a data folder that are the test's own; no sound, no
//! screen, no session bus. One test at a time: they count what the whole program does.

mod common;

use std::{
    collections::HashSet,
    fs,
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime},
};

use common::*;
use koema_onda::{
    indexer::{Indexer, NoFolder, Report},
    library::{Library, Problem, Unread},
    probe::Info,
    watch::{NoWatch, Pace},
};

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

const FAST: Pace = Pace {
    quiet: Duration::from_millis(500),
    longest: Duration::from_secs(20),
};

/// The names of the files that were read, with what was in each.
type Asked = Arc<Mutex<Vec<(String, String)>>>;

struct Person {
    all: tempfile::TempDir,
    asked: Asked,
    _alone: MutexGuard<'static, ()>,
}

fn name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

impl Person {
    fn new() -> Self {
        let alone = ONE_AT_A_TIME.lock().unwrap_or_else(|error| error.into_inner());
        setup();
        let all = temp();
        fs::create_dir_all(all.path().join("home/Music")).unwrap();
        Self {
            all,
            asked: Asked::default(),
            _alone: alone,
        }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.all.path().join("home/Music").join(path)
    }

    /// A file that was made some time ago.
    fn put(&self, path: &str) -> PathBuf {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, path.as_os_str().as_encoded_bytes()).unwrap();
        old(&path);
        path
    }

    /// Onda opens. A file with "again" in its name cannot be read.
    fn open(&self, pace: Pace) -> Onda<'_> {
        self.open_with(pace, &[self.all.path().join("home/Music")])
    }

    /// The same, with other folders in the library.
    fn open_with(&self, pace: Pace, folders: &[PathBuf]) -> Onda<'_> {
        let asked = self.asked.clone();
        let (data, home) = (self.all.path().join("data"), self.all.path().join("home"));
        let patience = Duration::from_secs(30);
        let indexer = Indexer::with_reading(&data, &home, folders, patience, Some(pace), move |path| {
            let what = fs::read_to_string(path).unwrap_or_default();
            asked.lock().unwrap().push((name(path), what));
            if name(path).contains("again") {
                return Err(Unread::again("codec"));
            }
            Ok(Info::default())
        });
        let mut onda = Onda {
            person: self,
            indexer,
            looks: Vec::new(),
        };
        onda.look();
        onda
    }

    /// The names of the files that were read since the last time.
    fn asked(&self) -> Vec<String> {
        let asked = std::mem::take(&mut *self.asked.lock().unwrap());
        asked.into_iter().map(|(name, _)| name).collect()
    }

    /// The same, once there are `count` or it is too late: a file that goes by another name is in the library with that
    /// name before it is read.
    fn asked_soon(&self, count: usize) -> Vec<String> {
        let end = Instant::now() + Duration::from_secs(20);
        while self.asked.lock().unwrap().len() < count && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.asked()
    }

    /// The songs in reach and those that are not, by the names of their files.
    fn songs(&self) -> (Vec<String>, Vec<String>) {
        let songs = Library::open(&self.all.path().join("data"))
            .unwrap()
            .songs()
            .unwrap();
        let (out, within): (Vec<_>, Vec<_>) = songs.into_iter().partition(|song| song.away);
        let names =
            |songs: Vec<koema_onda::library::Song>| songs.iter().map(|song| name(&song.sound)).collect();
        (names(within), names(out))
    }
}

struct Onda<'a> {
    person: &'a Person,
    indexer: Indexer,
    looks: Vec<Report>,
}

impl Onda<'_> {
    fn heard(&mut self) {
        if let Some(report) = self.indexer.report() {
            assert!(report.problem.is_none(), "{report:?}");
            self.looks.push(report);
        }
    }

    /// Waits for the next look at the folders to end.
    fn look(&mut self) -> &Report {
        let (before, end) = (self.looks.len(), Instant::now() + Duration::from_secs(60));
        while self.looks.len() == before {
            assert!(Instant::now() < end, "the folders are looked at");
            std::thread::sleep(Duration::from_millis(5));
            self.heard();
        }
        self.looks.last().unwrap()
    }

    /// Waits until the library has these songs, in and out of reach; how long it took.
    fn until(&mut self, within: &[&str], out: &[&str]) -> Duration {
        let begun = Instant::now();
        loop {
            let now = self.person.songs();
            if now.0 == within && now.1 == out {
                self.heard();
                return begun.elapsed();
            }
            assert!(
                begun.elapsed() < Duration::from_secs(20),
                "{now:?}, not {within:?} {out:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
            self.heard();
        }
    }

    /// The last look, once there is none going on.
    fn look_or_last(&mut self) -> &Report {
        self.rest(Duration::from_millis(300));
        self.looks.last().unwrap()
    }

    fn rest(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
            self.heard();
        }
    }
}

fn old(path: &Path) {
    let file = fs::File::options().append(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
}

/// The numbers of the files and folders the kernel watches for this program.
fn watched() -> HashSet<u64> {
    let told = fs::read_dir("/proc/self/fdinfo")
        .unwrap()
        .filter_map(|open| fs::read_to_string(open.unwrap().path()).ok());
    told.flat_map(|told| {
        let numbers = told.lines().filter(|line| line.starts_with("inotify "));
        let numbers = numbers.map(|line| {
            let after = line.split("ino:").nth(1).unwrap();
            u64::from_str_radix(after.split(' ').next().unwrap(), 16).unwrap()
        });
        numbers.collect::<Vec<_>>()
    })
    .collect()
}

fn number(path: &Path) -> u64 {
    fs::metadata(path).unwrap().ino()
}

#[test]
fn what_changes_with_onda_open_is_in_the_library_in_a_few_seconds_and_only_that_is_read() {
    let person = Person::new();
    person.put("a.mp3");
    person.put("b.mp3");
    let mut onda = person.open(Pace::default());
    assert_eq!(person.asked(), ["a.mp3", "b.mp3"]);
    let mut soon = |within: &[&str], how: &str, read: &[&str]| {
        let took = onda.until(within, &[]);
        assert!(took < Duration::from_secs(20), "{how}: {took:?}");
        assert_eq!(person.asked_soon(read.len()), read, "{how}");
    };
    person.put("c.mp3");
    soon(&["a.mp3", "b.mp3", "c.mp3"], "copied", &["c.mp3"]);
    fs::remove_file(person.at("a.mp3")).unwrap();
    soon(&["b.mp3", "c.mp3"], "deleted", &[]);
    fs::rename(person.at("b.mp3"), person.at("e.mp3")).unwrap();
    soon(&["c.mp3", "e.mp3"], "another name", &["e.mp3"]);
    person.put("New/Inside/d.mp3");
    soon(&["d.mp3", "c.mp3", "e.mp3"], "a folder that came", &["d.mp3"]);
    // and what comes to that folder afterwards
    person.put("New/Inside/f.mp3");
    soon(
        &["d.mp3", "f.mp3", "c.mp3", "e.mp3"],
        "in the folder that came",
        &["f.mp3"],
    );
    // written in its place, just now
    fs::write(person.at("c.mp3"), "other tags").unwrap();
    let end = Instant::now() + Duration::from_secs(8);
    while person.asked.lock().unwrap().is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(person.asked(), ["c.mp3"]);
}

#[test]
fn a_file_still_being_copied_is_read_once_when_it_stops_growing_and_others_do_not_wait_for_it() {
    let person = Person::new();
    let mut onda = person.open(Pace {
        quiet: Duration::from_secs(3),
        longest: Duration::from_secs(4),
    });
    let mut big = fs::File::create(person.at("big.mp3")).unwrap();
    let begun = Instant::now();
    let mut size = 0;
    while begun.elapsed() < Duration::from_secs(9) {
        big.write_all(b"0123456789").unwrap();
        size += 10;
        if size == 100 {
            person.put("small.mp3");
        }
        std::thread::sleep(Duration::from_millis(50));
        onda.heard();
    }
    assert!(onda.looks.len() > 1, "it looks before the end of the copy");
    assert_eq!(person.asked(), ["small.mp3"]);
    onda.until(&["big.mp3", "small.mp3"], &[]);
    onda.rest(Duration::from_secs(4));
    let asked = std::mem::take(&mut *person.asked.lock().unwrap());
    let sizes: Vec<_> = asked
        .iter()
        .map(|(name, what)| (name.as_str(), what.len()))
        .collect();
    assert_eq!(sizes, [("big.mp3", size)], "once, and whole");
}

#[test]
fn a_file_written_for_a_long_time_does_not_ask_for_a_look_again_and_again() {
    let person = Person::new();
    let mut onda = person.open(Pace {
        quiet: Duration::from_millis(500),
        longest: Duration::from_millis(500),
    });
    let mut file = fs::File::create(person.at("a.mp3")).unwrap();
    for _ in 0..80 {
        file.write_all(b"0123456789").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        onda.heard();
    }
    assert!(onda.looks.len() <= 3, "{}", onda.looks.len());
    drop(file);
    onda.until(&["a.mp3"], &[]);
}

#[test]
fn a_folder_that_is_still_being_copied_is_waited_for() {
    // written there, or moved to it from another place of the disk, which nobody writes to
    for moved in [false, true] {
        let person = Person::new();
        let aside = person.all.path().join("aside.mp3");
        let mut onda = person.open(Pace {
            quiet: Duration::from_secs(3),
            longest: Duration::from_secs(60),
        });
        fs::create_dir_all(person.at("New/Inside")).unwrap();
        // for much longer than the quiet time, which counts from the last one that came and not from the first
        for file in 0..50 {
            let name = format!("New/Inside/{file:02}.mp3");
            if moved {
                fs::write(&aside, &name).unwrap();
                old(&aside);
                fs::rename(&aside, person.at(&name)).unwrap();
            } else {
                person.put(&name);
            }
            std::thread::sleep(Duration::from_millis(100));
            onda.heard();
        }
        assert_eq!(onda.looks.len(), 1, "moved {moved}: only the one of the opening");
        onda.look();
        assert_eq!(person.asked().len(), 50, "moved {moved}");
    }
}

#[test]
fn a_file_passed_over_for_being_new_is_read_with_nothing_else_happening() {
    let person = Person::new();
    // the look comes at the same time as the file is new for: only the look itself knows that there is another to do
    let pace = Pace {
        quiet: Duration::from_secs(2),
        longest: Duration::from_millis(200),
    };
    let mut onda = person.open(pace);
    fs::write(person.at("a.mp3"), "a").unwrap();
    onda.look();
    assert!(person.asked().is_empty(), "it may still be being copied");
    onda.until(&["a.mp3"], &[]);
    assert_eq!(person.asked(), ["a.mp3"]);
    // the same when Onda opens in the middle of the copy
    drop(onda);
    fs::write(person.at("b.mp3"), "b").unwrap();
    let mut onda = person.open(pace);
    assert!(person.asked().is_empty());
    onda.until(&["a.mp3", "b.mp3"], &[]);
}

#[test]
fn thousands_of_files_at_once_are_one_look() {
    let person = Person::new();
    // the writing of so many may stop for a moment on a busy machine: that is not the end of it
    let quiet = Duration::from_secs(5);
    let mut onda = person.open(Pace { quiet, ..FAST });
    for file in 0..5_000 {
        person.put(&format!("{}/{file:04}.mp3", file / 100));
        if file % 100 == 0 {
            onda.heard();
        }
    }
    onda.look();
    // long enough for another look to come, and to end
    onda.rest(2 * quiet);
    assert_eq!(onda.looks.len(), 2, "the one of the opening, and one");
    assert_eq!(onda.looks[1].read, 5_000);
    assert_eq!(person.asked().len(), 5_000);
}

#[test]
fn a_disk_taken_out_with_onda_open_takes_no_song_away_and_they_come_back() {
    let person = Person::new();
    for file in ["a.mp3", "Rio/b.mp3"] {
        person.put(file);
    }
    let mut onda = person.open(FAST);
    let (music, aside) = (person.at(""), person.all.path().join("aside"));
    let music = music.components().as_path().to_owned();
    fs::rename(&music, &aside).unwrap();
    onda.until(&[], &["b.mp3", "a.mp3"]);
    assert_eq!(onda.look_or_last().refused, [(music.clone(), NoFolder::Missing)]);
    fs::rename(&aside, &music).unwrap();
    onda.until(&["b.mp3", "a.mp3"], &[]);
    // the empty place of the disk
    fs::rename(&music, &aside).unwrap();
    fs::create_dir(&music).unwrap();
    onda.until(&[], &["b.mp3", "a.mp3"]);
    fs::remove_dir(&music).unwrap();
    fs::rename(&aside, &music).unwrap();
    onda.until(&["b.mp3", "a.mp3"], &[]);
    // a rain of files taken out by hand: they leave, and come back as they were
    person.asked();
    fs::create_dir(&aside).unwrap();
    for file in ["a.mp3", "Rio"] {
        fs::rename(music.join(file), aside.join(file)).unwrap();
    }
    onda.until(&[], &[]);
    for file in ["a.mp3", "Rio"] {
        fs::rename(aside.join(file), music.join(file)).unwrap();
    }
    onda.until(&["b.mp3", "a.mp3"], &[]);
    assert!(person.asked().is_empty(), "nothing is read again");
}

#[test]
fn a_folder_missing_when_onda_opens_is_read_when_its_disk_comes_with_nothing_opened_again() {
    // the place of the disk is there, and what is on it is not; and then not even its place is
    for place in [true, false] {
        let person = Person::new();
        let (disk, aside) = (
            person.all.path().join("mnt/disk"),
            person.all.path().join("aside"),
        );
        fs::create_dir_all(aside.join("songs")).unwrap();
        fs::write(aside.join("songs/a.mp3"), "a").unwrap();
        old(&aside.join("songs/a.mp3"));
        fs::create_dir_all(person.all.path().join("mnt")).unwrap();
        if place {
            fs::create_dir(&disk).unwrap();
        }
        let songs = disk.join("songs");
        let mut onda = person.open_with(FAST, std::slice::from_ref(&songs));
        assert_eq!(onda.look_or_last().refused, [(songs.clone(), NoFolder::Missing)]);
        fs::rename(&aside, &disk).unwrap();
        onda.until(&["a.mp3"], &[]);
        assert!(onda.look_or_last().refused.is_empty());
    }
}

#[test]
fn nothing_runs_while_nothing_changes() {
    let person = Person::new();
    for folder in 0..50 {
        person.put(&format!("{folder}/a.mp3"));
    }
    let mut onda = person.open(FAST);
    fs::remove_dir_all(person.at("7")).unwrap();
    onda.look();
    onda.rest(Duration::from_secs(2));
    let looks = onda.looks.len();
    // how many times the threads of the library and of GLib woke up
    let woke = || -> u64 {
        let threads = fs::read_dir("/proc/self/task").unwrap();
        let status =
            threads.filter_map(|thread| fs::read_to_string(thread.unwrap().path().join("status")).ok());
        let ours = status.filter(|status| {
            ["Name:\tonda-library", "Name:\tgmain"]
                .iter()
                .any(|name| status.starts_with(name))
        });
        ours.flat_map(|status| {
            let times = status.lines().filter(|line| line.contains("ctxt_switches"));
            times
                .map(|line| line.split('\t').nth(1).unwrap().parse::<u64>().unwrap())
                .collect::<Vec<_>>()
        })
        .sum()
    };
    assert!(woke() > 0);
    // another program may have mounted something meanwhile, which wakes it once
    let still = (0..3).any(|_| {
        let before = woke();
        std::thread::sleep(Duration::from_secs(9));
        woke() == before
    });
    assert!(still);
    onda.heard();
    assert_eq!(onda.looks.len(), looks);
}

#[test]
fn no_file_is_held_and_the_watches_end_with_the_folder_and_with_onda() {
    let person = Person::new();
    person.put("a.mp3");
    person.put("Rio/b.mp3");
    person.put("Rio/Deep/d.mp3");
    let (music, rio) = (number(&person.at("")), number(&person.at("Rio")));
    let deep = number(&person.at("Rio/Deep"));
    let home = number(&person.all.path().join("home"));
    assert!(watched().is_disjoint(&HashSet::from([music, rio, home])));
    let mut onda = person.open(FAST);
    assert!(watched().is_superset(&HashSet::from([music, rio, deep, home])));
    let held = || {
        let open = fs::read_dir("/proc/self/fd").unwrap();
        open.filter_map(|open| fs::read_link(open.unwrap().path()).ok())
            .filter(|open| open.starts_with(person.all.path().join("home")))
            .collect::<Vec<_>>()
    };
    assert!(held().is_empty());
    // under another name, it is the same watch
    fs::rename(person.at("Rio"), person.at("Mar")).unwrap();
    onda.rest(Duration::from_secs(2));
    person.put("Mar/c.mp3");
    onda.until(&["d.mp3", "b.mp3", "c.mp3", "a.mp3"], &[]);
    fs::rename(person.at("Mar"), person.at("Rio")).unwrap();
    onda.rest(Duration::from_secs(2));
    // out of the library, and not deleted
    fs::rename(person.at("Rio"), person.all.path().join("Rio")).unwrap();
    onda.until(&["a.mp3"], &[]);
    onda.rest(Duration::from_millis(200));
    assert!(watched().is_disjoint(&HashSet::from([rio, deep])));
    assert!(watched().contains(&music));
    let begun = Instant::now();
    drop(onda);
    assert!(begun.elapsed() < Duration::from_secs(2), "it closes at once");
    assert!(watched().is_disjoint(&HashSet::from([music, rio, home])));
    assert!(held().is_empty());
}

#[test]
fn a_folder_that_the_system_does_not_watch_is_told_and_the_others_go_on() {
    let person = Person::new();
    person.put("a.mp3");
    person.put("Closed/b.mp3");
    let closed = person.at("Closed");
    // the kernel refuses a watch as it does when there are no more to give
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o311)).unwrap();
    let mut onda = person.open(FAST);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(onda.looks[0].unwatched, [(closed, NoWatch::Refused)]);
    // the change of the folder itself is told by the one it is in
    onda.until(&["b.mp3", "a.mp3"], &[]);
    assert!(onda.look_or_last().unwatched.is_empty());
}

#[test]
fn a_link_to_a_folder_is_followed_as_the_reading_follows_it() {
    let person = Person::new();
    person.put("a.mp3");
    let elsewhere = person.all.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let mut onda = person.open(FAST);
    std::os::unix::fs::symlink(&elsewhere, person.at("Link")).unwrap();
    onda.look();
    assert!(watched().contains(&number(&elsewhere)));
    fs::write(elsewhere.join("b.mp3"), "b").unwrap();
    onda.until(&["b.mp3", "a.mp3"], &[]);
    // a hidden one is not read, nor watched
    fs::create_dir(person.at(".Hidden")).unwrap();
    onda.rest(Duration::from_secs(1));
    assert!(!watched().contains(&number(&person.at(".Hidden"))));
}

#[test]
fn a_file_that_could_not_be_read_is_not_tried_again_because_another_changed() {
    let person = Person::new();
    person.put("again.mp3");
    let mut onda = person.open(FAST);
    assert_eq!(person.asked(), ["again.mp3"]);
    person.put("b.mp3");
    onda.until(&["b.mp3"], &[]);
    assert_eq!(person.asked(), ["b.mp3"]);
    // something happened to it
    fs::set_permissions(person.at("again.mp3"), fs::Permissions::from_mode(0o600)).unwrap();
    onda.look();
    assert_eq!(person.asked(), ["again.mp3"]);
}

#[test]
fn a_newer_onda_that_changes_the_library_while_this_one_is_open_ends_what_this_one_writes() {
    let mut wrong = Vec::new();
    // its version alone, and a form in which this one cannot even read
    for change in ["", "ALTER TABLE files RENAME COLUMN failure TO why;"] {
        let person = Person::new();
        person.put("a.mp3");
        let mut onda = person.open(FAST);
        onda.until(&["a.mp3"], &[]);
        onda.look_or_last();
        let other = rusqlite::Connection::open(person.all.path().join("data/onda/library.db")).unwrap();
        other.busy_timeout(Duration::from_secs(20)).unwrap();
        let version: i64 = other
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        other
            .execute_batch(&format!(
                "BEGIN IMMEDIATE; {change} PRAGMA user_version = {}; COMMIT;",
                version + 1
            ))
            .unwrap();
        person.put("b.mp3");
        let end = Instant::now() + Duration::from_secs(15);
        let mut problem = None;
        while problem.is_none() && Instant::now() < end {
            problem = onda.indexer.report().and_then(|report| report.problem);
            std::thread::sleep(Duration::from_millis(20));
        }
        let newer = matches!(problem, Some(Problem::Newer { found, known }) if (found, known) == (version + 1, version));
        let files: i64 = other
            .query_row("SELECT count(*) FROM files", [], |row| row.get(0))
            .unwrap();
        if !newer || files != 1 {
            wrong.push(format!("{change:?}: said {problem:?}, {files} files"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
