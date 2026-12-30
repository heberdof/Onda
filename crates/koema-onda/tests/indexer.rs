//! The folders of the library read into its database. Folders and files made by the test, a home and a data folder
//! that are the test's own: nothing of the person who runs it is looked at. No sound, no screen, no session bus.

mod common;

use std::{
    collections::HashMap,
    ffi::CString,
    fs,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt, symlink},
        process::ExitStatusExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant, SystemTime},
};

use common::{die_with_parent::SpawnTied, *};
use gtk4::{gdk_pixbuf, prelude::*};
use koema_onda::{
    folders,
    indexer::{Indexer, NoFolder, Report},
    library::{Done, File, Kept, Known, Library, Presence, Problem, Song, State, Unread},
    probe::Info,
    watch::Pace,
};

/// Far more than any of these readings takes.
const PATIENCE: Duration = Duration::from_secs(30);

/// A person with a folder of music.
struct Person {
    all: tempfile::TempDir,
}

/// What a test puts in the place of GStreamer, and the names of the files it was asked for.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

fn name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

impl Person {
    fn new() -> Self {
        setup();
        let all = temp();
        fs::create_dir_all(all.path().join("home/Música")).unwrap();
        Self { all }
    }

    fn home(&self) -> PathBuf {
        self.all.path().join("home")
    }

    fn data(&self) -> PathBuf {
        self.all.path().join("data")
    }

    fn music(&self) -> PathBuf {
        self.home().join("Música")
    }

    /// A file with something of its own in it.
    fn put(&self, path: &str) -> PathBuf {
        let path = self.music().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, path.as_os_str().as_bytes()).unwrap();
        path
    }

    fn read(&self) -> Report {
        over(&Indexer::start(&self.data(), &self.home(), &[self.music()]))
    }

    /// Starts to read with `read` in the place of GStreamer.
    fn start(&self, read: impl Fn(&Path) -> Result<Info, Unread> + Send + Sync + 'static) -> Indexer {
        Indexer::with_reading(&self.data(), &self.home(), &[self.music()], PATIENCE, None, read)
    }

    /// Reads with every file being a song, but for what `read` says; the names of the files that were read.
    fn read_as(
        &self,
        read: impl Fn(&Path) -> Result<Info, Unread> + Send + Sync + 'static,
    ) -> (Vec<String>, Report) {
        let asked = Asked::default();
        let noted = asked.clone();
        let report = over(&self.start(move |path| {
            noted.0.lock().unwrap().push(name(path));
            read(path)
        }));
        (asked.take(), report)
    }

    fn library(&self) -> Library {
        Library::open(&self.data()).unwrap()
    }

    fn known(&self) -> HashMap<String, Known> {
        let known = self.library().known().unwrap().into_iter();
        known.map(|known| (name(&known.file.path), known)).collect()
    }

    fn songs(&self) -> HashMap<String, Song> {
        let songs = self.library().songs().unwrap().into_iter();
        songs.map(|song| (name(&song.sound), song)).collect()
    }
}

/// Waits until there is nothing left to read.
fn over(indexer: &Indexer) -> Report {
    let end = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(report) = indexer.report() {
            assert!(report.problem.is_none(), "{report:?}");
            return report;
        }
        assert!(Instant::now() < end, "the reading ends");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn a_song(path: &Path) -> Result<Info, Unread> {
    Ok(Info {
        title: format!("song {}", name(path)),
        ..Info::default()
    })
}

/// What is in a folder: each file, its content and its date.
fn all_in(folder: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let date = fs::metadata(&path).unwrap().modified().unwrap();
        if path.is_dir() {
            found.push((path.clone(), Vec::new(), date));
            found.extend(all_in(&path));
        } else {
            found.push((path.clone(), fs::read(&path).unwrap(), date));
        }
    }
    found.sort();
    found
}

fn picture(path: &Path, kind: &str) {
    let picture = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 64, 64).unwrap();
    picture.fill(0x3060_90ff);
    picture.savev(path, kind, &[]).unwrap();
}

#[test]
fn each_format_goes_to_the_library_with_what_its_tags_say_and_nothing_of_the_person_changes() {
    let person = Person::new();
    let tags = r#"title=\"Maré\",artist=Ana,album=Rio,album-artist=\"Vários\",track-number=(uint)3,album-disc-number=(uint)2,date=(date)2001-02-03,datetime=(datetime)2001-02-03"#;
    for format in FORMATS {
        let path = person.music().join(format!("tone.{}", format.extension));
        make_tone(&path, *format, 3.0, 440, tags);
    }
    let made = VIDEO_FORMATS
        .iter()
        .map(|format| {
            let path = person.music().join(format!("film.{}", format.extension));
            make_video(&path, *format, 1.0, true);
            name(&path)
        })
        .collect::<Vec<_>>();
    picture(&person.music().join("cover.jpg"), "jpeg");
    let words = person.music().join("tone.lrc");
    fs::write(&words, "[00:00.00]words").unwrap();
    let before = all_in(&person.home());
    let holding = held(&words);
    let caches = koema_onda::cover::cache_dir();
    let copies = || fs::read_dir(&caches).map_or(0, |folder| folder.count());
    let covers = copies();

    let report = person.read();
    assert!(nobody_opened(&holding), "the words beside a song are not read");
    drop(holding);
    assert_eq!(report.read, FORMATS.len() + made.len());
    assert!(
        report.unseen.is_empty() && report.refused.is_empty(),
        "{report:?}"
    );
    assert_eq!(all_in(&person.home()), before, "the person's files as they were");
    assert_eq!(copies(), covers, "no cover is copied");
    let mut beside: Vec<String> = fs::read_dir(person.data().join("onda"))
        .unwrap()
        .map(|entry| name(&entry.unwrap().path()))
        .collect();
    beside.sort();
    assert_eq!(beside, ["library.db", "library.lock"]);

    let (songs, known) = (person.songs(), person.known());
    for format in FORMATS {
        let file = format!("tone.{}", format.extension);
        let song = &songs[&file];
        assert!(!song.video, "{file}");
        assert!(!song.format.is_empty(), "{file}");
        let length = song.duration.unwrap() as f64 / 1e9;
        assert!((2.9..3.2).contains(&length), "{file}: {length}");
        assert_eq!(
            (song.title.as_str(), song.artist.as_str()),
            ("Maré", "Ana"),
            "{file}"
        );
        assert_eq!(
            (song.album.as_str(), song.album_artist.as_str()),
            ("Rio", "Vários"),
            "{file}"
        );
        assert_eq!(song.year, Some(2001), "{file}");
        // a WAV has no place for these
        if format.extension != "wav" {
            assert_eq!((song.number, song.disc), (Some(3), Some(2)), "{file}");
        }
    }
    for file in &made {
        assert!(songs[file].video, "{file}");
        assert_eq!(songs[file].title, "film");
        // a transport stream does not say how long it is
        if file != "film.ts" {
            assert!(songs[file].duration.unwrap() > 500_000_000, "{file}");
        }
    }
    for (file, known) in &known {
        let meta = fs::metadata(person.music().join(file)).unwrap();
        assert_eq!(known.state, State::Read, "{file}");
        assert_eq!(known.file.size, meta.len() as i64);
        assert!(
            known
                .file
                .is_as_it_was(&koema_onda::library::File::of(Path::new(""), &meta))
        );
        assert!(known.added > 0);
    }

    // read again: only what changed, and the date it came to the library stays
    let wav = person.music().join("tone.wav");
    fs::File::open(&wav)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    assert_eq!(person.read().read, 1);
    let again = person.known();
    assert_ne!(again["tone.wav"].file, known["tone.wav"].file);
    for (file, known) in &known {
        assert_eq!(again[file].added, known.added, "{file}");
    }
}

/// The rows of the songs in the database: the number of each, its name and when its file came.
fn rows(person: &Person) -> HashMap<String, (i64, i64)> {
    let db = rusqlite::Connection::open(person.data().join("onda/library.db")).unwrap();
    db.prepare("SELECT title, tracks.id, added FROM tracks JOIN files ON files.id = file")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// The names of the songs in reach, and of those that are not.
fn in_and_out(person: &Person) -> (Vec<String>, Vec<String>) {
    let (out, within): (Vec<_>, Vec<_>) = person
        .library()
        .songs()
        .unwrap()
        .into_iter()
        .partition(|song| song.away);
    let names = |songs: Vec<Song>| songs.iter().map(|song| name(&song.sound)).collect();
    (names(within), names(out))
}

/// The library of `person` without the rows of the files that are gone, which are never deleted, and one read from
/// nothing out of the same folders say the same; but for the numbers of the rows and when each file came.
fn is_as_one_read_from_nothing_but_for_the_rows_of_what_is_gone(person: &Person) {
    let told = |data: &Path| {
        let library = Library::open(data).unwrap();
        let mut known = library.known().unwrap();
        known.retain(|known| known.presence != Presence::Gone);
        let mut folders = library.folders().unwrap();
        folders.values_mut().for_each(|folder| folder.parent = None);
        let within: Vec<_> = known
            .iter_mut()
            .map(|known| {
                (known.added, known.id) = (0, 0);
                folders[&known.folder.take().unwrap()].clone()
            })
            .collect();
        (known, within, library.songs().unwrap())
    };
    let nothing = temp();
    over(&Indexer::with_reading(
        nothing.path(),
        &person.home(),
        &[person.music()],
        PATIENCE,
        None,
        by_what_is_in_it,
    ));
    assert_eq!(told(&person.data()), told(nothing.path()));
}

/// A song with no title of its own, and what is in its file as the artist.
fn by_what_is_in_it(path: &Path) -> Result<Info, Unread> {
    Ok(Info {
        artist: fs::read_to_string(path).unwrap(),
        ..Info::default()
    })
}

#[test]
fn a_library_that_breaks_while_it_is_read_is_told_as_broken_and_kept_apart() {
    let person = Person::new();
    person.put("a.mp3");
    person.read_as(a_song);
    person.put("b.mp3");
    let (file, broken) = (person.data().join("onda/library.db"), vec![7u8; 100_000]);
    let (at, with) = (file.clone(), broken.clone());
    let indexer = person.start(move |path| {
        // it was sound when it was opened
        fs::write(&at, &with).unwrap();
        a_song(path)
    });
    let mut report = None;
    let end = Instant::now() + Duration::from_secs(60);
    while report.is_none() && Instant::now() < end {
        report = indexer.report();
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(indexer);
    match report.unwrap().problem {
        Some(Problem::Damaged(to)) => assert_eq!(fs::read(to).unwrap(), broken),
        other => panic!("{other:?}"),
    }
    assert!(!file.exists());
    // and the next one is made anew
    assert_eq!(person.read_as(a_song).1.read, 2);
}

#[test]
fn what_changed_while_onda_was_closed_is_read_and_nothing_else_is() {
    let person = Person::new();
    for file in ["a.mp3", "b.mp3", "c.mp3", "Rio/d.mp3"] {
        person.put(file);
    }
    assert_eq!(person.read_as(by_what_is_in_it).0.len(), 4);
    let before = rows(&person);
    person.put("Rio/new.mp3");
    fs::write(person.music().join("b.mp3"), "other tags").unwrap();
    fs::remove_file(person.music().join("c.mp3")).unwrap();
    let (read, _) = person.read_as(by_what_is_in_it);
    assert_eq!(read, ["b.mp3", "new.mp3"]);
    is_as_one_read_from_nothing_but_for_the_rows_of_what_is_gone(&person);
    assert_eq!(person.known()["c.mp3"].presence, Presence::Gone);
    assert_eq!(person.read_as(by_what_is_in_it).0, [""; 0], "nothing changed");
    let after = rows(&person);
    assert!(
        before.iter().all(|(song, row)| after[song] == *row),
        "no row is deleted"
    );
}

#[test]
fn a_song_put_back_is_the_same_song_and_is_not_read_again() {
    let person = Person::new();
    for file in ["a.mp3", "b.mp3"] {
        person.put(file);
    }
    person.read_as(a_song);
    let before = rows(&person);
    let (song, kept) = (person.music().join("a.mp3"), person.all.path().join("a.mp3"));
    fs::rename(&song, &kept).unwrap();
    person.read_as(a_song);
    assert_eq!(in_and_out(&person), (vec!["b.mp3".into()], vec![]));
    // from a copy, with the date it had: another file for the disk
    let date = fs::metadata(&kept).unwrap().modified().unwrap();
    fs::copy(&kept, &song).unwrap();
    fs::File::open(&song).unwrap().set_modified(date).unwrap();
    assert_eq!(person.read_as(a_song).0, [""; 0]);
    assert_eq!(
        in_and_out(&person),
        (vec!["a.mp3".into(), "b.mp3".into()], vec![])
    );
    assert_eq!(rows(&person), before);
}

#[test]
fn a_song_renamed_and_changed_at_once_is_the_same_where_the_disk_keeps_the_numbers() {
    setup();
    // on the disk where the program is built, and on that of the temporary files
    for place in [Path::new(env!("CARGO_TARGET_TMPDIR")), &std::env::temp_dir()] {
        let all = tempfile::tempdir_in(place).unwrap();
        fs::create_dir_all(all.path().join("home/Música")).unwrap();
        let kind = gio::File::for_path(place)
            .query_filesystem_info("filesystem::type", gio::Cancellable::NONE)
            .unwrap()
            .attribute_as_string("filesystem::type")
            .unwrap();
        let keeps = ["ext3/ext4", "btrfs", "xfs", "f2fs"].contains(&&kind[..]);
        println!("{kind}: {keeps}");
        let person = Person { all };
        for file in ["a.mp3", "b.mp3", "c.mp3"] {
            person.put(file);
        }
        person.read_as(by_what_is_in_it);
        let before = rows(&person);
        for (from, to) in [("a.mp3", "1.mp3"), ("b.mp3", "2.mp3"), ("c.mp3", "3.mp3")] {
            fs::rename(person.music().join(from), person.music().join(to)).unwrap();
            fs::write(person.music().join(to), "other tags").unwrap();
        }
        person.read_as(by_what_is_in_it);
        let after = rows(&person);
        for (was, is) in [("a", "1"), ("b", "2"), ("c", "3")] {
            assert_eq!(after[is] == before[was], keeps, "{kind}: {was}");
        }
    }
}

#[test]
fn a_link_to_a_song_of_another_disk_is_the_same_with_another_name() {
    setup();
    // the folder on the disk where the program is built, the songs on that of the temporary files
    let all = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let elsewhere = temp();
    let disk = |folder: &Path| fs::metadata(folder).unwrap().dev();
    if disk(all.path()) == disk(elsewhere.path()) {
        println!("one disk only: nothing to see");
        return;
    }
    fs::create_dir_all(all.path().join("home/Música")).unwrap();
    let person = Person { all };
    let music = person.music();
    for song in ["a", "b"] {
        let far = elsewhere.path().join(song);
        fs::write(&far, song).unwrap();
        symlink(&far, music.join(song).with_extension("mp3")).unwrap();
    }
    person.read_as(by_what_is_in_it);
    let before = rows(&person);
    fs::rename(music.join("a.mp3"), music.join("1.mp3")).unwrap();
    fs::rename(music.join("b.mp3"), music.join("2.mp3")).unwrap();
    fs::write(elsewhere.path().join("b"), "other tags").unwrap();
    person.read_as(by_what_is_in_it);
    let after = rows(&person);
    assert_eq!(after["1"], before["a"]);
    assert_ne!(
        after["2"], before["b"],
        "one that changed as well is not known again"
    );
}

#[test]
fn a_file_with_another_name_or_in_another_folder_is_the_same_song() {
    let person = Person::new();
    for file in ["1.mp3", "2.mp3", "3.mp3", "Rio/d.mp3", "Rio/e.mp3"] {
        person.put(file);
    }
    person.read_as(by_what_is_in_it);
    let before = rows(&person);
    let at = |path: &str| person.music().join(path);
    // each takes the name of the next, and a folder changes its name
    for (from, to) in [
        ("3.mp3", "4.mp3"),
        ("2.mp3", "3.mp3"),
        ("1.mp3", "2.mp3"),
        ("Rio", "Mar"),
    ] {
        fs::rename(at(from), at(to)).unwrap();
    }
    let (read, _) = person.read_as(by_what_is_in_it);
    assert_eq!(
        read,
        ["2.mp3", "3.mp3", "4.mp3"],
        "those in the folder have the same name"
    );
    is_as_one_read_from_nothing_but_for_the_rows_of_what_is_gone(&person);
    let after = rows(&person);
    assert_eq!(after.len(), 5);
    for (was, is) in [("1", "2"), ("2", "3"), ("3", "4"), ("d", "d"), ("e", "e")] {
        assert_eq!(after[is], before[was], "{was}");
    }
}

#[test]
fn a_file_replaced_in_its_place_is_read_again_in_its_row() {
    let person = Person::new();
    for file in ["a.mp3", "b.mp3"] {
        person.put(file);
    }
    person.read_as(by_what_is_in_it);
    let before = rows(&person);
    // the same number on the disk and the same date it was made
    fs::write(person.music().join("a.mp3"), "another song").unwrap();
    assert_eq!(person.read_as(by_what_is_in_it).0, ["a.mp3"]);
    assert_eq!(person.songs()["a.mp3"].artist, "another song");
    assert_eq!(rows(&person), before);
}

/// Each song by what is in its file: the number of its row, the name of its file, and whether it left the library.
fn whose(person: &Person) -> HashMap<String, (i64, String, bool)> {
    let db = rusqlite::Connection::open(person.data().join("onda/library.db")).unwrap();
    db.prepare("SELECT artist, tracks.id, sound, presence = 'gone' FROM tracks JOIN files ON files.id = file")
        .unwrap()
        .query_map([], |row| {
            let sound = String::from_utf8(row.get(2)?).unwrap();
            Ok((row.get(0)?, (row.get(1)?, name(Path::new(&sound)), row.get(3)?)))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Dates the file some hours ago: two songs have the same date only when they were made for a test.
fn old(path: &Path, hours: u64) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(3600 * hours))
        .unwrap();
}

#[test]
fn in_an_album_with_other_numbers_each_song_is_the_same_and_only_the_deleted_one_leaves() {
    let person = Person::new();
    let at = |number: i32| person.music().join(format!("{number:02}.mp3"));
    for number in 1..=12 {
        fs::write(at(number), format!("song {number}")).unwrap();
        old(&at(number), number as u64);
    }
    person.read_as(by_what_is_in_it);
    let before = whose(&person);
    fs::remove_file(at(1)).unwrap();
    for number in 2..=12 {
        fs::rename(at(number), at(number - 1)).unwrap();
    }
    person.read_as(by_what_is_in_it);
    is_as_one_read_from_nothing_but_for_the_rows_of_what_is_gone(&person);
    let after = whose(&person);
    assert_eq!(after.len(), 12, "no row is deleted");
    assert_eq!(after["song 1"], (before["song 1"].0, "01.mp3".into(), true));
    for number in 2..=12 {
        let song = format!("song {number}");
        let name = format!("{:02}.mp3", number - 1);
        assert_eq!(after[&song], (before[&song].0, name, false), "{song}");
    }
    assert_eq!(person.read_as(by_what_is_in_it).0, [""; 0]);
    assert_eq!(whose(&person), after, "and so it stays");
}

#[test]
fn a_song_that_takes_the_name_of_a_deleted_one_is_still_itself() {
    let person = Person::new();
    let at = |name: &str| person.music().join(name);
    fs::write(at("bad.mp3"), "the bad copy").unwrap();
    fs::write(at("good.mp3"), "the good one").unwrap();
    old(&at("good.mp3"), 1);
    person.read_as(by_what_is_in_it);
    let before = whose(&person);
    fs::rename(at("bad.mp3"), person.all.path().join("bad.mp3")).unwrap();
    fs::rename(at("good.mp3"), at("bad.mp3")).unwrap();
    person.read_as(by_what_is_in_it);
    is_as_one_read_from_nothing_but_for_the_rows_of_what_is_gone(&person);
    let after = whose(&person);
    assert_eq!(
        after["the good one"],
        (before["the good one"].0, "bad.mp3".into(), false)
    );
    assert_eq!(
        after["the bad copy"],
        (before["the bad copy"].0, "bad.mp3".into(), true)
    );

    // the name is free again, and the bad copy is put back: from a copy of it, another file for the disk
    fs::rename(at("bad.mp3"), at("good.mp3")).unwrap();
    let kept = person.all.path().join("bad.mp3");
    fs::copy(&kept, at("bad.mp3")).unwrap();
    let date = fs::metadata(&kept).unwrap().modified().unwrap();
    fs::File::open(at("bad.mp3")).unwrap().set_modified(date).unwrap();
    person.read_as(by_what_is_in_it);
    assert_eq!(whose(&person), before);
}

#[test]
fn a_file_the_library_does_not_know_takes_the_name_and_the_row_of_the_one_it_replaces() {
    let person = Person::new();
    let song = person.music().join("song.mp3");
    fs::write(&song, "the bad copy").unwrap();
    person.read_as(by_what_is_in_it);
    let row = whose(&person)["the bad copy"].0;
    fs::write(person.all.path().join("good.mp3"), "the good one, longer").unwrap();
    fs::remove_file(&song).unwrap();
    fs::rename(person.all.path().join("good.mp3"), &song).unwrap();
    person.read_as(by_what_is_in_it);
    let after = whose(&person);
    assert_eq!(
        after,
        HashMap::from([("the good one, longer".into(), (row, "song.mp3".into(), false))])
    );
}

#[test]
fn a_folder_that_is_missing_empty_or_closed_takes_nothing_away_and_its_songs_come_back() {
    let person = Person::new();
    for file in ["a.mp3", "Rio/b.mp3", "Rio/Mar/c.mp3"] {
        person.put(file);
    }
    person.read_as(a_song);
    let before = rows(&person);
    let all = || vec!["c.mp3".to_owned(), "b.mp3".into(), "a.mp3".into()];
    let music = person.music();
    let aside = person.all.path().join("aside");
    let closed = |folder: &Path, mode| fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
    let back = |how: &str| {
        assert_eq!(person.read_as(a_song).0, [""; 0], "{how}: nothing is read again");
        assert_eq!(in_and_out(&person), (all(), vec![]), "{how}");
        assert_eq!(rows(&person), before, "{how}");
    };

    fs::rename(&music, &aside).unwrap();
    person.read_as(a_song);
    assert_eq!(in_and_out(&person), (vec![], all()), "missing");
    fs::create_dir(&music).unwrap();
    person.read_as(a_song);
    assert_eq!(in_and_out(&person), (vec![], all()), "the empty place of a disk");
    fs::remove_dir(&music).unwrap();
    fs::rename(&aside, &music).unwrap();
    back("the whole folder");

    closed(&music, 0o000);
    person.read_as(a_song);
    closed(&music, 0o755);
    assert_eq!(in_and_out(&person), (vec![], all()), "closed");
    back("closed");

    // one inside
    let inside = |how: &str| {
        person.read_as(a_song);
        let out = vec!["c.mp3".to_owned(), "b.mp3".into()];
        assert_eq!(in_and_out(&person), (vec!["a.mp3".into()], out), "{how}");
    };
    closed(&music.join("Rio"), 0o000);
    inside("closed");
    closed(&music.join("Rio"), 0o755);
    back("one inside, closed");
    fs::rename(music.join("Rio"), &aside).unwrap();
    fs::create_dir(music.join("Rio")).unwrap();
    inside("empty");
    fs::remove_dir(music.join("Rio")).unwrap();
    symlink(person.all.path().join("no disk"), music.join("Rio")).unwrap();
    inside("a link to a disk that is not there");
    fs::remove_file(music.join("Rio")).unwrap();
    fs::rename(&aside, music.join("Rio")).unwrap();
    back("one inside");
}

/// Gives the files whose path ends in `of` another disk, by its number.
fn on_disk(person: &Person, of: &str, number: i64) {
    let db = rusqlite::Connection::open(person.data().join("onda/library.db")).unwrap();
    let change = "UPDATE files SET device = ?1 WHERE path LIKE '%' || ?2";
    assert!(db.execute(change, rusqlite::params![number, of]).unwrap() > 0);
}

#[test]
fn a_disk_that_is_not_there_is_not_taken_for_deleted_songs_by_what_is_in_its_place() {
    let person = Person::new();
    for file in ["a.mp3", "Disk/b.mp3"] {
        person.put(file);
    }
    person.read_as(a_song);
    // as if it was on a disk of its own, whose place is another folder with something else in it
    on_disk(&person, "b.mp3", -1);
    fs::rename(person.music().join("Disk"), person.all.path().join("aside")).unwrap();
    person.put("Disk/note.txt");
    person.read_as(a_song);
    assert_eq!(in_and_out(&person), (vec!["a.mp3".into()], vec!["b.mp3".into()]));
}

#[test]
fn a_file_that_is_still_there_tells_that_its_disk_is_under_another_number() {
    let person = Person::new();
    for file in ["a.mp3", "b.mp3", "c.mp3"] {
        person.put(file);
    }
    person.read_as(a_song);
    on_disk(&person, ".mp3", -1);
    fs::remove_file(person.music().join("b.mp3")).unwrap();
    assert_eq!(person.read_as(a_song).0, [""; 0]);
    assert_eq!(
        in_and_out(&person),
        (vec!["a.mp3".into(), "c.mp3".into()], vec![])
    );
}

#[test]
fn a_song_deleted_from_a_disk_that_gives_other_numbers_to_its_files_leaves() {
    let person = Person::new();
    for file in ["a.mp3", "b.mp3", "c.mp3"] {
        person.put(file);
    }
    person.read_as(a_song);
    let db = rusqlite::Connection::open(person.data().join("onda/library.db")).unwrap();
    db.execute("UPDATE files SET inode = -inode", []).unwrap();
    fs::remove_file(person.music().join("b.mp3")).unwrap();
    assert_eq!(person.read_as(a_song).0, [""; 0]);
    assert_eq!(
        in_and_out(&person),
        (vec!["a.mp3".into(), "c.mp3".into()], vec![])
    );
}

#[test]
fn another_disk_with_the_same_number_in_the_same_place_takes_no_song_away() {
    let person = Person::new();
    let (place, aside) = (person.music(), person.all.path().join("aside"));
    fs::create_dir(&aside).unwrap();
    for file in ["one.mp3", "two.mp3"] {
        person.put(file);
    }
    // the folders of the test are on one disk: they have the same number, as two disks in the same socket
    let change = |out: &str, within: &str| {
        fs::rename(&place, aside.join(out)).unwrap();
        fs::rename(aside.join(within), &place).unwrap();
    };
    person.read_as(a_song);
    fs::create_dir(aside.join("other")).unwrap();
    fs::write(aside.join("other/three.mp3"), "another").unwrap();
    change("first", "other");
    let first = || vec!["one.mp3".to_owned(), "two.mp3".into()];
    // the second time, the songs of the other disk are known too
    for time in 1..=3 {
        person.read_as(a_song);
        assert_eq!(in_and_out(&person), (vec!["three.mp3".into()], first()), "{time}");
    }
    change("other", "first");
    assert_eq!(person.read_as(a_song).0, [""; 0]);
    assert_eq!(in_and_out(&person), (first(), vec!["three.mp3".into()]));
}

#[test]
fn the_songs_of_a_folder_that_was_emptied_leave_with_it_there_or_not() {
    let person = Person::new();
    for file in ["a.mp3", "Rio/Mar/b.mp3", "Rio/Mar/c.mp3", "Rio/d.mp3"] {
        person.put(file);
    }
    person.read_as(a_song);
    let look = |stay: &[&str], away: &[&str], how: &str| {
        person.read_as(a_song);
        let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        assert_eq!(in_and_out(&person), (names(stay), names(away)), "{how}");
    };
    let music = person.music();
    for file in ["b.mp3", "c.mp3"] {
        fs::remove_file(music.join("Rio/Mar").join(file)).unwrap();
    }
    look(&["d.mp3", "a.mp3"], &[], "emptied, and still there");
    fs::remove_file(music.join("Rio/d.mp3")).unwrap();
    fs::remove_dir(music.join("Rio/Mar")).unwrap();
    look(&["a.mp3"], &[], "the folder above, with nothing left in it");
    // the last ones of the library, with nothing known left to tell of the disk
    person.put("cover.jpg");
    fs::remove_file(music.join("a.mp3")).unwrap();
    fs::remove_dir_all(music.join("Rio")).unwrap();
    look(&[], &[], "deleted at once");
}

#[test]
fn an_emptied_folder_that_cannot_be_told_from_another_takes_no_song_away() {
    let empty = |how: &dyn Fn(&Person, &Path)| {
        let person = Person::new();
        for file in ["a.mp3", "Disk/b.mp3"] {
            person.put(file);
        }
        person.read_as(a_song);
        how(&person, &person.music().join("Disk"));
        person.read_as(a_song);
        in_and_out(&person)
    };
    let out = (vec!["a.mp3".to_owned()], vec!["b.mp3".to_owned()]);
    let place_of_a_disk = |person: &Person, place: &Path| {
        fs::rename(place, person.all.path().join("aside")).unwrap();
        fs::create_dir(place).unwrap();
    };
    assert_eq!(empty(&place_of_a_disk), out, "the place of a disk that is out");
    let dateless = |person: &Person, place: &Path| {
        let db = rusqlite::Connection::open(person.data().join("onda/library.db")).unwrap();
        db.execute("UPDATE folders SET created = NULL", []).unwrap();
        fs::remove_file(place.join("b.mp3")).unwrap();
    };
    assert_eq!(empty(&dateless), out, "a disk that keeps no date");
    let closed = |_: &Person, place: &Path| {
        fs::remove_file(place.join("b.mp3")).unwrap();
        fs::set_permissions(place, fs::Permissions::from_mode(0o000)).unwrap();
    };
    assert_eq!(empty(&closed), out, "one that does not let itself be listed");
}

#[test]
fn a_sheet_deleted_after_its_sound_leaves() {
    let person = Person::new();
    let disc = person.put("disc.flac");
    let sheet = disc.with_extension("cue");
    person.put("cover.jpg");
    fs::write(
        &sheet,
        "FILE \"disc.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"Um\"\n    INDEX 01 00:00:00\n",
    )
    .unwrap();
    person.read_as(a_song);
    fs::remove_file(&disc).unwrap();
    person.read_as(a_song);
    assert_eq!(in_and_out(&person), (vec![], vec!["disc.flac".into()]));
    fs::remove_file(&sheet).unwrap();
    person.read_as(a_song);
    assert_eq!(in_and_out(&person), (vec![], vec![]));
}

#[test]
fn the_place_of_a_disk_that_is_out_proves_nothing_deleted() {
    let person = Person::new();
    for file in ["a.mp3", "Disk/Rio/b.mp3"] {
        person.put(file);
    }
    person.read_as(a_song);
    let (place, aside) = (person.music().join("Disk"), person.all.path().join("aside"));
    // as if it was on a disk of its own
    on_disk(&person, "b.mp3", -1);
    let db = rusqlite::Connection::open(person.data().join("onda/library.db")).unwrap();
    db.execute("UPDATE folders SET apart = 1 WHERE path LIKE '%/Disk'", [])
        .unwrap();
    fs::rename(&place, &aside).unwrap();
    let out = (vec!["a.mp3".to_owned()], vec!["b.mp3".to_owned()]);
    person.read_as(a_song);
    assert_eq!(in_and_out(&person), out, "its place went with it");
    // the place, with a folder of the same name in it, is another folder
    fs::create_dir_all(place.join("Rio")).unwrap();
    fs::write(place.join("Rio/note.txt"), "").unwrap();
    fs::write(place.join("note.txt"), "").unwrap();
    for time in 1..=2 {
        person.read_as(a_song);
        assert_eq!(in_and_out(&person), out, "{time}");
    }
    fs::remove_dir_all(&place).unwrap();
    fs::rename(&aside, &place).unwrap();
    person.read_as(a_song);
    assert_eq!(
        in_and_out(&person),
        (vec!["b.mp3".into(), "a.mp3".into()], vec![])
    );
}

#[test]
fn a_song_that_was_deleted_does_not_come_back_when_its_folder_is_out_of_reach() {
    let person = Person::new();
    for file in ["a.mp3", "b.mp3"] {
        person.put(file);
    }
    person.read_as(a_song);
    fs::remove_file(person.music().join("b.mp3")).unwrap();
    person.read_as(a_song);
    let aside = person.all.path().join("aside");
    fs::rename(person.music(), &aside).unwrap();
    for how in ["missing", "empty"] {
        person.read_as(a_song);
        assert_eq!(in_and_out(&person), (vec![], vec!["a.mp3".into()]), "{how}");
        fs::create_dir_all(person.music()).unwrap();
    }
    fs::remove_dir(person.music()).unwrap();
    fs::rename(&aside, person.music()).unwrap();
    person.read_as(a_song);
    assert_eq!(in_and_out(&person), (vec!["a.mp3".into()], vec![]));
}

#[test]
fn the_songs_of_a_sheet_follow_it() {
    let person = Person::new();
    let disc = person.put("Disco/disc.flac");
    // a song that stays tells that the disk is there
    person.put("stays.mp3");
    person.read_as(a_song);
    let whole = rows(&person)["song disc.flac"];
    let sheet = "FILE \"disc.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"Um\"\n    INDEX 01 00:00:00\n";
    fs::write(disc.with_extension("cue"), sheet).unwrap();
    person.read_as(a_song);
    let one = rows(&person)["Um"];
    let titles = || -> Vec<(String, PathBuf, bool)> {
        let songs = person.library().songs().unwrap().into_iter();
        let songs = songs.filter(|song| name(&song.sound) != "stays.mp3");
        songs.map(|song| (song.title, song.sound, song.away)).collect()
    };
    assert_eq!(titles(), [("Um".into(), disc.clone(), false)]);
    let moved = person.music().join("Rio");
    fs::rename(person.music().join("Disco"), &moved).unwrap();
    person.read_as(a_song);
    assert_eq!(titles(), [("Um".into(), moved.join("disc.flac"), false)]);
    assert_eq!(rows(&person)["Um"], one);
    // the sheet without its sound, and the sound without its sheet
    let aside = person.all.path().join("disc.flac");
    fs::rename(moved.join("disc.flac"), &aside).unwrap();
    person.read_as(a_song);
    assert_eq!(titles(), [("Um".into(), moved.join("disc.flac"), true)]);
    fs::rename(&aside, moved.join("disc.flac")).unwrap();
    person.read_as(a_song);
    assert_eq!(titles(), [("Um".into(), moved.join("disc.flac"), false)]);
    fs::rename(&moved, person.music().join("Disco")).unwrap();
    person.read_as(a_song);
    fs::remove_file(disc.with_extension("cue")).unwrap();
    person.read_as(a_song);
    assert_eq!(titles(), [("song disc.flac".into(), disc.clone(), false)]);
    assert_eq!(
        rows(&person)["song disc.flac"],
        whole,
        "the song it was before the sheet"
    );
}

#[test]
fn a_sheet_goes_as_its_songs_and_the_big_file_does_not_go_again() {
    let person = Person::new();
    let disc = person.music().join("disco.flac");
    make_tone(
        &disc,
        FORMATS[0],
        4.0,
        440,
        "artist=Ana,album=Outro,album-disc-number=(uint)2",
    );
    // it was there before the sheet
    person.read();
    assert_eq!(person.songs()["disco.flac"].title, "disco");
    let sheet = person.music().join("disco.cue");
    let text = "PERFORMER \"Maria\"\nTITLE \"Disco\"\nFILE \"disco.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"Um\"\n    \
                INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 00:02:00\n";
    fs::write(&sheet, text).unwrap();
    let report = person.read();
    assert_eq!(report.read, 1);
    let library = person.library();
    let songs = library.songs().unwrap();
    assert_eq!(songs.len(), 2, "{songs:?}");
    assert!(songs.iter().all(|song| song.sound == disc && !song.video));
    assert_eq!(songs[0].title, "Um");
    assert_eq!(
        songs[1].title, "",
        "the window names it, in the language of the person"
    );
    assert_eq!([songs[0].number, songs[1].number], [Some(1), Some(2)]);
    assert_eq!(songs[0].album, "Disco");
    assert_eq!(songs[0].artist, "Maria");
    assert_eq!(songs[0].disc, Some(2));
    assert_eq!(songs[0].duration, Some(2_000_000_000));
    let rest = songs[1].duration.unwrap();
    assert!(
        (1_900_000_000..2_200_000_000).contains(&rest),
        "up to the end: {rest}"
    );
    assert_eq!(songs[1].cue.unwrap().from, 150);
    drop(library);
    assert_eq!(person.read().read, 0, "nothing changed");
    // the sound changes and the sheet does not
    make_tone(&disc, FORMATS[0], 5.0, 440, "artist=Ana");
    assert_eq!(person.read().read, 1);
    assert!(person.library().songs().unwrap()[1].duration.unwrap() > 2_800_000_000);
    // the sheet has one song less
    fs::write(&sheet, text.split("  TRACK 02").next().unwrap()).unwrap();
    person.read();
    assert_eq!(person.library().songs().unwrap().len(), 1);
}

#[test]
fn a_file_that_is_no_sound_is_noted_and_read_again_only_when_it_changes() {
    let person = Person::new();
    let file = person.put("texto.mp3");
    fs::write(&file, "words, words and more words\n".repeat(50)).unwrap();
    assert_eq!(person.read().read, 1);
    let known = person.known();
    assert_eq!(known["texto.mp3"].state, State::Bad);
    assert_eq!(known["texto.mp3"].failure.as_deref(), Some("not-media"));
    assert!(person.songs().is_empty());
    assert_eq!(person.read().read, 0);
    // a picture with the name of a song
    picture(&file, "png");
    assert_eq!(person.read().read, 1);
    assert_eq!(person.known()["texto.mp3"].state, State::Bad);
    assert!(person.songs().is_empty());
    make_tone(&file, FORMATS[2], 1.0, 440, "");
    assert_eq!(person.read().read, 1);
    assert_eq!(person.known()["texto.mp3"].state, State::Read);
    assert_eq!(person.known()["texto.mp3"].failure, None);
    assert_eq!(person.songs().len(), 1);
}

#[test]
fn a_failure_that_may_not_be_of_the_file_is_tried_again_and_takes_no_song_away() {
    let person = Person::new();
    person.put("a.mp3");
    person.put("b.mp3");
    person.read_as(a_song);
    assert_eq!(person.songs().len(), 2);
    for why in ["unreadable", "other", "unsupported:FLAC"] {
        // it looks changed, as one on a disk that is going may
        fs::write(person.music().join("a.mp3"), why).unwrap();
        let (read, _) = person.read_as(move |_| Err(Unread::again(why)));
        assert_eq!(read, ["a.mp3"]);
        let known = person.known();
        assert_eq!(known["a.mp3"].state, State::Again);
        assert_eq!(known["a.mp3"].failure.as_deref(), Some(why));
        assert_eq!(person.songs().len(), 2, "what was known of it stays");
    }
    let (read, _) = person.read_as(a_song);
    assert_eq!(read, ["a.mp3"]);
    assert_eq!(person.known()["a.mp3"].state, State::Read);
}

#[test]
fn a_file_the_person_may_not_open_is_tried_again() {
    let person = Person::new();
    let file = person.music().join("tom.flac");
    make_tone(&file, FORMATS[0], 1.0, 440, "");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&file).is_ok() {
        return eprintln!("skipped: who runs this may read every file");
    }
    person.read();
    let known = person.known();
    assert_eq!(known["tom.flac"].state, State::Again);
    assert_eq!(known["tom.flac"].failure.as_deref(), Some("unreadable"));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    person.read();
    assert_eq!(person.known()["tom.flac"].state, State::Read);
}

#[test]
fn what_could_not_be_looked_at_is_told() {
    let person = Person::new();
    person.put("a.mp3");
    symlink("nowhere", person.music().join("gone.mp3")).unwrap();
    let shut = person.music().join("shut");
    fs::create_dir(&shut).unwrap();
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
    let all_is_open = fs::read_dir(&shut).is_ok();
    let (read, report) = person.read_as(a_song);
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(read, ["a.mp3"]);
    let mut unseen: Vec<String> = report.unseen.iter().map(|path| name(path)).collect();
    unseen.sort();
    if all_is_open {
        return eprintln!("skipped: who runs this may read every folder");
    }
    assert_eq!(unseen, ["gone.mp3", "shut"]);
}

#[test]
fn a_folder_that_is_missing_or_is_the_whole_home_is_not_read_and_the_reason_is_told() {
    let person = Person::new();
    person.put("a.mp3");
    let (home, all) = (person.home(), person.all.path().to_owned());
    let link = all.join("link");
    symlink(&home, &link).unwrap();
    let missing = home.join("Vídeos");
    let folders = [
        missing.clone(),
        home.clone(),
        all.clone(),
        link.clone(),
        "/".into(),
    ];
    let report = over(&Indexer::with_reading(
        &person.data(),
        &home,
        &folders,
        PATIENCE,
        None,
        a_song,
    ));
    assert_eq!(
        report.refused,
        [
            (missing, NoFolder::Missing),
            (home, NoFolder::WholeHome),
            (all, NoFolder::WholeHome),
            (link, NoFolder::WholeHome),
            ("/".into(), NoFolder::WholeHome),
        ]
    );
    assert_eq!(report.read, 0);
    assert!(person.known().is_empty());
}

#[test]
fn a_link_to_another_folder_is_followed_and_one_to_the_home_or_the_root_is_not() {
    let person = Person::new();
    person.put("a.mp3");
    fs::write(person.home().join("private.mp3"), "x").unwrap();
    let other = person.all.path().join("disk");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("b.mp3"), "b").unwrap();
    symlink(&other, person.music().join("disk")).unwrap();
    symlink(person.home(), person.music().join("home")).unwrap();
    symlink("/", person.music().join("root")).unwrap();
    symlink(person.music(), person.music().join("itself")).unwrap();
    let (read, report) = person.read_as(a_song);
    assert_eq!(read, ["a.mp3", "b.mp3"], "{report:?}");
}

#[test]
fn one_file_by_two_paths_is_one_song_also_the_next_time() {
    let person = Person::new();
    let first = person.put("m.mp3");
    symlink(&first, person.music().join("n.mp3")).unwrap();
    fs::hard_link(&first, person.music().join("o.mp3")).unwrap();
    assert_eq!(person.read_as(a_song).0, ["m.mp3"]);
    // a name that comes before does not make it another
    fs::hard_link(&first, person.music().join("a.mp3")).unwrap();
    assert_eq!(person.read_as(a_song).0, [""; 0]);
    assert_eq!(person.known().len(), 1);
}

#[test]
fn a_pipe_with_the_name_of_a_song_holds_nothing() {
    let person = Person::new();
    person.put("b.mp3");
    unsafe extern "C" {
        fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
    }
    for pipe in ["a.mp3", "a.cue"] {
        let path = CString::new(person.music().join(pipe).as_os_str().as_bytes()).unwrap();
        // SAFETY: the path ends in a zero
        assert_eq!(unsafe { mkfifo(path.as_ptr(), 0o600) }, 0);
    }
    let begun = Instant::now();
    assert_eq!(person.read_as(a_song).0, ["b.mp3"]);
    assert!(begun.elapsed() < Duration::from_secs(5));
    assert_eq!(person.known().len(), 1, "the pipes are not files of the library");
}

#[test]
fn a_file_that_changes_while_it_is_read_does_not_count_as_read() {
    let person = Person::new();
    person.put("a.mp3");
    let (_, _) = person.read_as(|path| {
        fs::write(path, "it goes on being copied").unwrap();
        a_song(path)
    });
    assert_eq!(person.known()["a.mp3"].state, State::Again);
    assert!(person.songs().is_empty());
    assert_eq!(person.read_as(a_song).0, ["a.mp3"]);
    assert_eq!(person.songs().len(), 1);
}

#[test]
fn a_file_that_does_not_answer_does_not_hold_the_others() {
    let person = Person::new();
    for file in ["a.mp3", "b.mp3", "c.mp3"] {
        person.put(file);
    }
    // a sheet whose reading stands still, as on a disk that stopped
    let sheet = person.put("a.cue");
    let held = Held::new(&sheet);
    let read = |path: &Path| {
        if name(path) == "a.mp3" {
            std::thread::sleep(Duration::from_secs(60));
        }
        a_song(path)
    };
    let patience = Duration::from_secs(2);
    let begun = Instant::now();
    let folders = [person.music()];
    over(&Indexer::with_reading(
        &person.data(),
        &person.home(),
        &folders,
        patience,
        None,
        read,
    ));
    assert!(begun.elapsed() < Duration::from_secs(10));
    assert!(held.is_waited_for());
    let known = person.known();
    assert_eq!(known["a.mp3"].state, State::Again);
    assert_eq!(known["a.mp3"].failure.as_deref(), Some("no-answer"));
    assert_eq!(known["a.cue"].state, State::Again);
    assert_eq!(
        (known["b.mp3"].state, known["c.mp3"].state),
        (State::Read, State::Read)
    );
    // the next time it comes after the new ones
    drop(held);
    person.put("d.mp3");
    let (read, _) = person.read_as(a_song);
    assert_eq!(read, ["d.mp3", "a.mp3"]);
}

#[test]
fn a_disk_that_stops_answering_is_left_for_the_next_time() {
    let person = Person::new();
    for at in 0..6 {
        person.put(&format!("{at}.mp3"));
    }
    let begun = Instant::now();
    let report = over(&Indexer::with_reading(
        &person.data(),
        &person.home(),
        &[person.music()],
        Duration::from_millis(500),
        None,
        |path: &Path| {
            std::thread::sleep(Duration::from_secs(60));
            a_song(path)
        },
    ));
    assert_eq!(report.read, 3, "each leaves a thread behind");
    assert!(begun.elapsed() < Duration::from_secs(10));
    assert_eq!(person.known().len(), 3, "nothing is said of the others");
    let (mut read, _) = person.read_as(a_song);
    read.sort();
    assert_eq!(read.len(), 6, "{read:?}");
}

/// Holds `file`: whoever opens it waits, as on a disk that does not answer, until what is returned is dropped.
fn held(path: &Path) -> fs::File {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn fcntl(file: i32, what: i32, ...) -> i32;
        fn signal(number: i32, what: usize) -> usize;
    }
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    // a write lease; the signal says that somebody wants the file, and would end the test
    unsafe {
        signal(29, 1);
        assert_eq!(
            fcntl(file.as_raw_fd(), 1024, 1),
            0,
            "{}",
            std::io::Error::last_os_error()
        );
    }
    file
}

/// Whether the lease is still whole: it is not from the moment somebody opens the file.
fn nobody_opened(held: &fs::File) -> bool {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn fcntl(file: i32, what: i32, ...) -> i32;
    }
    unsafe { fcntl(held.as_raw_fd(), 1025) == 1 }
}

#[test]
fn a_disk_that_stops_answering_does_not_take_a_wait_and_a_thread_from_each_sheet() {
    let person = Person::new();
    person.put("a.mp3");
    let sheets: Vec<_> = (0..8).map(|at| person.put(&format!("{at}.cue"))).collect();
    let holding: Vec<_> = sheets.iter().map(|sheet| held(sheet)).collect();
    let begun = Instant::now();
    let report = over(&Indexer::with_reading(
        &person.data(),
        &person.home(),
        &[person.music()],
        Duration::from_secs(4),
        None,
        a_song,
    ));
    let took = begun.elapsed();
    assert!(
        took < Duration::from_secs(12),
        "three waits of two seconds, not {took:?}"
    );
    assert_eq!(report.read, 0, "nothing else is asked of that disk");
    assert!(person.known().is_empty(), "and nothing is said of what is on it");
    drop(holding);
    assert_eq!(person.read_as(a_song).1.read, 9, "all are tried the next time");
}

#[test]
fn it_goes_on_from_where_it_was_closed_and_closing_does_not_wait_for_the_file() {
    let person = Person::new();
    for at in 0..6 {
        person.put(&format!("{at}.mp3"));
    }
    let (tell, reached) = mpsc::channel();
    let tell = Mutex::new(tell);
    let indexer = person.start(move |path| {
        if name(path) == "3.mp3" {
            tell.lock().unwrap().send(()).unwrap();
            std::thread::sleep(Duration::from_secs(20));
        }
        a_song(path)
    });
    reached.recv_timeout(Duration::from_secs(20)).unwrap();
    let begun = Instant::now();
    drop(indexer);
    let took = begun.elapsed();
    assert!(took < Duration::from_millis(500), "closing took {took:?}");
    assert_eq!(person.songs().len(), 3);
    // the one that was being read did nothing wrong
    let (read, _) = person.read_as(a_song);
    assert_eq!(read, ["4.mp3", "5.mp3", "3.mp3"]);
    assert_eq!(person.songs().len(), 6);
}

#[test]
fn a_write_refused_because_another_program_holds_the_library_is_not_lost() {
    let person = Person::new();
    person.put("a.mp3");
    person.put("b.mp3");
    drop(person.library());
    let database = person.data().join("onda/library.db");
    let (tell, reached) = mpsc::channel();
    let tell = Mutex::new(tell);
    let (go, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let indexer = person.start(move |path| {
        if name(path) == "a.mp3" {
            tell.lock().unwrap().send(()).unwrap();
            wait.lock().unwrap().recv().unwrap();
        }
        a_song(path)
    });
    reached.recv_timeout(Duration::from_secs(20)).unwrap();
    let other = rusqlite::Connection::open(database).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    go.send(()).unwrap();
    // longer than a write waits by itself
    std::thread::sleep(Duration::from_secs(4));
    assert!(indexer.report().is_none(), "it waits");
    other.execute_batch("ROLLBACK").unwrap();
    over(&indexer);
    drop(indexer);
    assert_eq!(person.songs().len(), 2);
}

/// Runs the test `name` again in a program of its own, for the reading of `person`'s folder with `how` in the
/// environment.
fn in_another_program(test: &str, person: &Person, how: &str) -> std::process::Child {
    Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture"])
        .env("ONDA_READS", person.all.path())
        .env("ONDA_HOW", how)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn_tied()
        .unwrap()
}

/// What the other program does: reads until it is over.
fn the_other_program() -> bool {
    let Some(all) = std::env::var_os("ONDA_READS").map(PathBuf::from) else {
        return false;
    };
    let deadly = std::env::var("ONDA_HOW").unwrap() == "deadly";
    let home = all.join("home");
    over(&Indexer::with_reading(
        &all.join("data"),
        &home,
        &[home.join("Música")],
        PATIENCE,
        None,
        move |path| {
            if deadly && name(path) == "b.mp3" {
                std::process::abort();
            }
            // a file takes some time, so that there is a middle to be cut in
            std::thread::sleep(Duration::from_millis(2));
            a_song(path)
        },
    ));
    true
}

#[test]
fn a_file_that_brings_onda_down_is_passed_over_and_then_has_one_chance_more() {
    if the_other_program() {
        return;
    }
    let person = Person::new();
    for file in ["a.mp3", "b.mp3", "c.mp3"] {
        person.put(file);
    }
    let run = || {
        let test = "a_file_that_brings_onda_down_is_passed_over_and_then_has_one_chance_more";
        let ended = in_another_program(test, &person, "deadly").wait().unwrap();
        (ended.signal().is_some(), person.library().known().unwrap())
    };
    let states = |known: &[Known]| known.iter().map(|known| known.state).collect::<Vec<_>>();
    let (fell, known) = run();
    assert!(fell);
    assert_eq!(states(&known), [State::Read, State::Reading]);
    let (fell, known) = run();
    assert!(!fell, "passed over");
    assert_eq!(states(&known), [State::Read, State::Again, State::Read]);
    assert_eq!(known[1].failure.as_deref(), Some("deadly"));
    let (fell, _) = run();
    assert!(fell, "the second chance");
    for _ in 0..3 {
        let (fell, known) = run();
        assert!(!fell);
        assert_eq!(states(&known), [State::Read, State::Bad, State::Read]);
        assert_eq!(known[1].failure.as_deref(), Some("deadly"));
    }
    // another file under the same name
    fs::write(person.music().join("b.mp3"), "a good one now").unwrap();
    assert_eq!(person.read_as(a_song).0, ["b.mp3"]);
    assert_eq!(person.known()["b.mp3"].state, State::Read);
}

#[test]
fn closing_onda_in_the_middle_of_a_file_gives_it_back_its_chance() {
    let person = Person::new();
    person.put("a.mp3");
    person.read_as(a_song);
    let mut library = person.library();
    let file = library.known().unwrap().remove(0).file;
    let mut cut = |closed: bool| {
        library.turn(None, Some((&file, None)), 1).unwrap();
        if closed {
            library.take_back().unwrap();
        } else {
            assert_eq!(library.count_deaths().unwrap().len(), 1);
        }
        library.known().unwrap()[0].state
    };
    assert_eq!([cut(false), cut(true), cut(false)], [State::Again; 3]);
    assert_eq!(cut(false), State::Bad, "twice, with no closing between them");
}

#[test]
fn killed_at_any_moment_the_library_is_whole_and_the_rest_is_read_after() {
    if the_other_program() {
        return;
    }
    let person = Person::new();
    let count = 300;
    for at in 0..count {
        person.put(&format!("{at:03}.mp3"));
    }
    let test = "killed_at_any_moment_the_library_is_whole_and_the_rest_is_read_after";
    let mut kept = 0;
    let mut cut = 0;
    for round in 0..12 {
        let mut child = in_another_program(test, &person, "");
        std::thread::sleep(Duration::from_millis(60 + round * 13));
        cut += usize::from(child.try_wait().unwrap().is_none());
        child.kill().unwrap();
        child.wait().unwrap();
        // opening it checks the whole file
        let library = person.library();
        let (known, songs) = (library.known().unwrap(), library.songs().unwrap());
        let of = |state| known.iter().filter(|known| known.state == state).count();
        assert!(of(State::Reading) <= 1);
        assert_eq!(
            of(State::Read),
            songs.len(),
            "each file with its song, or neither"
        );
        assert!(songs.len() >= kept, "what was read stays");
        kept = songs.len();
    }
    println!("cut {cut} times, {kept} of {count} read");
    assert!(cut > 3, "most were cut in the middle");
    // twice: one that was cut in is passed over the first time
    person.read_as(a_song);
    person.read_as(a_song);
    let songs = person.songs();
    assert!(songs.len() >= count - 1, "{}", songs.len());
    assert!(songs.values().all(|song| song.title.starts_with("song ")));
}

/// Seconds and memory for many files, by hand: `ONDA_FILES=10000` and where they go in `TMPDIR`.
#[test]
#[ignore = "takes minutes"]
fn measured() {
    let person = Person::new();
    let count: usize = std::env::var("ONDA_FILES").map_or(1000, |count| count.parse().unwrap());
    let mut models = Vec::new();
    for format in FORMATS {
        let path = person.all.path().join(format!("model.{}", format.extension));
        make_tone(&path, *format, 20.0, 440, "title=Maré,artist=Ana,album=Rio");
        models.push((path, format.extension));
    }
    for format in VIDEO_FORMATS.iter().take(1) {
        let path = person.all.path().join(format!("film.{}", format.extension));
        make_video(&path, *format, 20.0, true);
        models.push((path, format.extension));
    }
    // twenty in each folder, and one video in about each eight files
    for at in 0..count {
        let folder = person.music().join(format!("{:04}", at / 20));
        fs::create_dir_all(&folder).unwrap();
        let (model, extension) = &models[at % models.len()];
        fs::copy(model, folder.join(format!("{at:05}.{extension}"))).unwrap();
    }
    let memory = || -> u64 {
        let status = fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find(|line| line.starts_with("VmRSS")).unwrap();
        line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() / 1024
    };
    let before = memory();
    let begun = Instant::now();
    let indexer = Indexer::start(&person.data(), &person.home(), &[person.music()]);
    let mut most = 0;
    let report = loop {
        if let Some(report) = indexer.report() {
            break report;
        }
        most = most.max(memory());
        std::thread::sleep(Duration::from_millis(100));
    };
    println!(
        "{} files in {:?}; memory {before} MB before, {most} MB at most",
        report.read,
        begun.elapsed()
    );
    let begun = Instant::now();
    let report = over(&Indexer::start(&person.data(), &person.home(), &[person.music()]));
    println!("again: {} files in {:?}", report.read, begun.elapsed());
    assert_eq!(person.library().songs().unwrap().len(), count);
}

#[test]
fn the_songs_are_given_as_they_are_found_and_each_keeps_its_number_when_its_file_is_read_again() {
    let person = Person::new();
    for file in 0..8 {
        person.put(&format!("{file}.mp3"));
    }
    let slow = |path: &Path| {
        std::thread::sleep(Duration::from_millis(400));
        by_what_is_in_it(path)
    };
    /// What is given, each time, until the end.
    fn given(indexer: &Indexer) -> Vec<Vec<Kept>> {
        let mut all = Vec::new();
        loop {
            // the end first: what was given before it is taken after it
            let ended = indexer.report().is_some();
            all.extend(indexer.kept());
            if ended {
                return all;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let first = given(&person.start(slow));
    let counts: Vec<usize> = first.iter().map(Vec::len).collect();
    assert_eq!((counts[0], counts[counts.len() - 1]), (0, 8));
    assert!(
        counts.is_sorted() && counts.iter().any(|count| (1..8).contains(count)),
        "{counts:?}"
    );
    assert!(
        counts.len() <= 6,
        "about once a second, and not at each file: {counts:?}"
    );

    // the next time it begins as it was left, before anything is read
    fs::write(person.music().join("3.mp3"), "another song").unwrap();
    let second = given(&person.start(slow));
    let last = first.last().unwrap();
    assert_eq!(second[0], *last);
    let now = second.last().unwrap();
    assert_eq!(now[3].song.artist, "another song");
    let numbers = |kept: &[Kept]| kept.iter().map(|kept| (kept.id, kept.added)).collect::<Vec<_>>();
    assert_eq!(numbers(now), numbers(last));
}

/// Reads these folders with every file being a song; the names of the files that were read.
fn read_these(person: &Person, folders: &[PathBuf]) -> Vec<String> {
    let asked = Asked::default();
    let noted = asked.clone();
    let read = move |path: &Path| {
        noted.0.lock().unwrap().push(name(path));
        a_song(path)
    };
    let indexer = Indexer::with_reading(&person.data(), &person.home(), folders, PATIENCE, None, read);
    over(&indexer);
    asked.take()
}

fn names_of(person: &Person) -> Vec<String> {
    let mut names: Vec<String> = person.songs().into_keys().collect();
    names.sort();
    names
}

#[test]
fn a_folder_taken_out_takes_its_songs_and_no_file_and_they_are_the_same_when_it_is_back() {
    let person = Person::new();
    let disk = person.all.path().join("disk/songs");
    fs::create_dir_all(&disk).unwrap();
    person.put("a.mp3");
    fs::write(disk.join("b.mp3"), "b").unwrap();
    // its name begins with that of the other
    let beside = person.all.path().join("disk/songs of others");
    fs::create_dir_all(&beside).unwrap();
    fs::write(beside.join("c.mp3"), "c").unwrap();
    let all = [person.music(), disk.clone(), beside.clone()];
    assert_eq!(read_these(&person, &all), ["a.mp3", "b.mp3", "c.mp3"]);
    let (files, before) = (all_in(person.all.path().join("disk").as_path()), person.known());

    assert!(read_these(&person, &[person.music(), beside.clone()]).is_empty());
    assert_eq!(names_of(&person), ["a.mp3", "c.mp3"]);
    assert_eq!(
        all_in(person.all.path().join("disk").as_path()),
        files,
        "no file is touched"
    );

    // back: the same songs, and nothing is read again
    assert!(read_these(&person, &all).is_empty());
    assert_eq!(names_of(&person), ["a.mp3", "b.mp3", "c.mp3"]);
    let now = person.known();
    assert_eq!(
        (now["b.mp3"].id, now["b.mp3"].added),
        (before["b.mp3"].id, before["b.mp3"].added)
    );

    // the folder of music may go as any other, and all of them
    read_these(&person, &[disk]);
    assert_eq!(names_of(&person), ["b.mp3"]);
    read_these(&person, &[]);
    assert!(names_of(&person).is_empty());
}

#[test]
fn a_folder_taken_out_is_out_before_the_others_are_looked_at() {
    let person = Person::new();
    let disk = person.all.path().join("disk");
    fs::create_dir_all(&disk).unwrap();
    person.put("a.mp3");
    fs::write(disk.join("b.mp3"), "b").unwrap();
    read_these(&person, &[person.music(), disk]);
    person.put("new.mp3");
    // the first list that is given, while a file is being read
    let (tell, told) = mpsc::channel::<()>();
    let told = Mutex::new(told);
    let read = move |path: &Path| {
        let _ = told.lock().unwrap().recv_timeout(PATIENCE);
        a_song(path)
    };
    let indexer = Indexer::with_reading(
        &person.data(),
        &person.home(),
        &[person.music()],
        PATIENCE,
        None,
        read,
    );
    let begun = Instant::now();
    let kept = loop {
        if let Some(kept) = indexer.kept() {
            break kept;
        }
        assert!(begun.elapsed() < PATIENCE);
        std::thread::yield_now();
    };
    let first: Vec<String> = kept.iter().map(|kept| name(&kept.song.sound)).collect();
    assert_eq!(first, ["a.mp3"]);
    tell.send(()).unwrap();
    over(&indexer);
}

#[test]
fn a_folder_taken_out_while_it_is_read_is_not_read_to_its_end() {
    let person = Person::new();
    let disk = person.all.path().join("disk");
    fs::create_dir_all(&disk).unwrap();
    for at in 0..50 {
        fs::write(disk.join(format!("{at:02}.mp3")), format!("{at}")).unwrap();
    }
    let asked = Asked::default();
    let noted = asked.clone();
    let (begin, begun) = mpsc::channel();
    // the first file is read until the gate opens
    let (gate, waits) = mpsc::channel::<()>();
    let waits = Mutex::new(waits);
    let of_the_reading = Arc::new(());
    let goes_on = Arc::downgrade(&of_the_reading);
    let read = move |path: &Path| {
        let _its = &of_the_reading;
        noted.0.lock().unwrap().push(name(path));
        let _ = begin.send(());
        let _ = waits.lock().unwrap().recv();
        a_song(path)
    };
    let both = [person.music(), disk];
    let indexer = Indexer::with_reading(&person.data(), &person.home(), &both, PATIENCE, None, read);
    begun.recv_timeout(PATIENCE).unwrap();
    // what taking a folder out does: this one ends, and another begins with the others. It does not wait for the file
    let going = Instant::now();
    drop(indexer);
    assert!(going.elapsed() < PATIENCE / 3, "{:?}", going.elapsed());
    drop(gate);
    let end = Instant::now() + PATIENCE;
    while goes_on.strong_count() > 0 {
        assert!(Instant::now() < end, "the reading ends");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(asked.take(), ["00.mp3"]);
    assert!(read_these(&person, &[person.music()]).is_empty());
    assert!(names_of(&person).is_empty());
}

#[test]
fn what_a_late_reading_wrote_of_a_folder_taken_out_leaves_at_the_next_look() {
    let person = Person::new();
    let disk = person.all.path().join("disk");
    fs::create_dir_all(&disk).unwrap();
    let late = disk.join("late.mp3");
    fs::write(&late, "late").unwrap();
    let pace = Pace {
        quiet: Duration::from_millis(100),
        longest: Duration::from_secs(5),
    };
    let only = [person.music()];
    let indexer = Indexer::with_reading(
        &person.data(),
        &person.home(),
        &only,
        PATIENCE,
        Some(pace),
        a_song,
    );
    over(&indexer);
    // the one before this was slow to end
    let file = File::of(&late, &fs::metadata(&late).unwrap());
    let done = Done {
        path: late.clone(),
        songs: Ok(vec![Song {
            sound: late,
            ..Song::default()
        }]),
    };
    let mut library = person.library();
    library.turn(None, Some((&file, None)), 1).unwrap();
    library.turn(Some(&done), None, 1).unwrap();
    assert_eq!(names_of(&person), ["late.mp3"]);
    person.put("a.mp3");
    let end = Instant::now() + PATIENCE;
    while names_of(&person) != ["a.mp3"] {
        assert!(Instant::now() < end, "{:?}", names_of(&person));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn songs_stay_where_the_list_of_folders_is_not_known() {
    let person = Person::new();
    let disk = person.all.path().join("disk");
    fs::create_dir_all(&disk).unwrap();
    person.put("a.mp3");
    fs::write(disk.join("b.mp3"), "b").unwrap();
    read_these(&person, &[person.music(), disk.clone()]);
    let settings = person.all.path().join("settings");
    fs::create_dir_all(settings.join("onda")).unwrap();
    let written = |text: &str| {
        fs::write(settings.join("onda/config.toml"), text).unwrap();
        over(&folders::follow(&person.data(), &person.home(), &settings));
        names_of(&person)
    };
    for wrong in ["this is not [toml", "[library]\nfolders = \"/media/a\""] {
        assert_eq!(written(wrong), ["a.mp3", "b.mp3"], "{wrong}");
    }
    // never changed, on a system that names no folder (as this one, whose home is the test's)
    assert!(folders::of_the_system().is_empty());
    assert_eq!(written(""), ["a.mp3", "b.mp3"]);
    // written, with one of them only, and one that is no whole path
    let one = format!("[library]\nfolders = [\"{}\", \"songs\"]", disk.display());
    assert_eq!(written(&one), ["b.mp3"]);
    assert_eq!(written("[library]\nfolders = []"), Vec::<String>::new());
}

#[test]
fn a_folder_with_no_whole_path_is_missing_and_is_not_looked_for_where_onda_was_started() {
    let person = Person::new();
    // the tests are started in the folder of the program, which has this one
    assert!(Path::new("src").is_dir());
    let folders = ["src".into()];
    let report = over(&Indexer::with_reading(
        &person.data(),
        &person.home(),
        &folders,
        PATIENCE,
        None,
        a_song,
    ));
    assert_eq!(report.refused, [("src".into(), NoFolder::Missing)]);
}

#[test]
fn a_folder_in_another_of_the_list_gives_each_song_once_whatever_their_order() {
    let person = Person::new();
    person.put("a.mp3");
    person.put("Rio/b.mp3");
    let (music, rio) = (person.music(), person.music().join("Rio"));
    assert_eq!(read_these(&person, &[music.clone(), rio.clone()]).len(), 2);
    assert_eq!(person.library().kept().unwrap().len(), 2);
    assert!(read_these(&person, &[rio.clone(), music]).is_empty());
    assert_eq!(person.library().kept().unwrap().len(), 2);
    // the outer one goes, and the inner one stays with its songs
    assert!(read_these(&person, &[rio]).is_empty());
    assert_eq!(names_of(&person), ["b.mp3"]);
}

#[test]
fn songs_that_went_to_a_folder_added_later_are_the_same_ones() {
    let person = Person::new();
    person.put("a.mp3");
    read_these(&person, &[person.music()]);
    let before = person.known()["a.mp3"].id;
    let disk = person.all.path().join("disk");
    fs::rename(person.music(), &disk).unwrap();
    // the old folder is taken out and the new one put in at once
    assert!(read_these(&person, std::slice::from_ref(&disk)).is_empty());
    let now = &person.known()["a.mp3"];
    assert_eq!((now.id, now.presence), (before, Presence::Here));
    assert_eq!(now.file.path, disk.join("a.mp3"));
}
