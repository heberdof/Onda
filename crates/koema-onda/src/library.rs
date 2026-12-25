//! The database of the library: one SQLite file, `onda/library.db`, in the user's data folder.
//!
//! What it holds cannot all be read again from the music (playlists, what was played), so opening it never
//! throws anything away: a file made by a newer Onda is left as it is, a damaged one is set aside under
//! another name, and before the form of an existing file changes a copy of it is kept beside it.
//!
//! SQLite keeps its ordinary journal here, not the `-wal` one, which does not work in a home folder on the
//! network. Where the network folder has no locks there is no library. (Moving to `-wal` asks for a new look at how a
//! newer file is left as it is: only opening and closing one of those may write in it.)

use std::{
    ffi::OsStr,
    fs::{self, DirBuilder, OpenOptions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rusqlite::{Connection, ErrorCode, MAIN_DB, Transaction, TransactionBehavior, params};

/// The oldest SQLite the database is used with (3.45.3, as SQLite writes it in one number). The build does
/// not promise it: a system with an older one is linked all the same.
const OLDEST_SQLITE: i32 = 3_045_003;

/// How long a library that another Onda is opening or writing is waited for, each time.
const WAIT: Duration = Duration::from_secs(2);

/// The name of the copy of the library while its form changes.
const PASSING_COPY: &str = "library-unfinished.db";

/// One change of the form of the database. The version of a file is how many of these it has been through.
type Step = fn(&Transaction) -> rusqlite::Result<()>;

/// Every change, in order. A step that went out in a release is never edited: a new one is added after it. None
/// writes a table in words newer than [`OLDEST_SQLITE`]: an older SQLite calls a form it cannot read damage.
///
/// A disk that fails while the form changes may leave the library broken and the copy made just before it, still
/// under its passing name, as the only good one: [`set_aside`] gives that copy a name no later change removes.
const STEPS: &[Step] = &[files_table];

fn files_table(db: &Transaction) -> rusqlite::Result<()> {
    // the path as bytes: a file name need not be text
    db.execute_batch(
        "CREATE TABLE files (
             id INTEGER PRIMARY KEY,
             path BLOB NOT NULL UNIQUE,
             size INTEGER NOT NULL,
             modified INTEGER NOT NULL
         ) STRICT;",
    )
}

/// Why there is no library. Nothing is lost in any of these; Onda plays without the library.
#[derive(Debug)]
pub enum Problem {
    /// A newer Onda made the file: its version, and the newest one this program knows.
    Newer { found: i64, known: i64 },
    /// The SQLite of the system is too old: its version, as SQLite writes it in one number.
    OldSqlite(i32),
    /// The file was damaged, and is now this one. The next opening begins a new library.
    Damaged(PathBuf),
    /// The folder or a file in it cannot be made, read, or moved out of the way.
    Folder(io::Error),
    /// SQLite could not open, read, copy or change the file (no permission, a disk that fails or is full,
    /// another Onda using it). The file stays where it is.
    Database(rusqlite::Error),
}

impl From<rusqlite::Error> for Problem {
    fn from(error: rusqlite::Error) -> Self {
        Problem::Database(error)
    }
}

/// The open library.
#[derive(Debug)]
pub struct Library {
    db: Connection,
    /// The damaged files that were set aside in this and in earlier times, still there: playlists may be in them.
    pub set_aside: Vec<PathBuf>,
}

/// A file of the library, as it was when it was last read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: PathBuf,
    pub size: i64,
    /// When it was last changed, in nanoseconds since 1970.
    pub modified: i64,
}

/// The folder of Onda's data, inside the user's data folder `data_home`.
pub fn dir(data_home: &Path) -> PathBuf {
    data_home.join("onda")
}

impl Library {
    /// Opens the library under `data_home`, making it when there is none and bringing an older one up to date.
    /// It may wait for another Onda and it reads the whole file: not for the thread of the window.
    pub fn open(data_home: &Path) -> Result<Library, Problem> {
        open_with(data_home, STEPS)
    }

    /// Keeps `file`, in place of what was known of the same path.
    pub fn keep_file(&self, file: &File) -> rusqlite::Result<()> {
        self.db
            .prepare_cached(
                "INSERT INTO files (path, size, modified) VALUES (?1, ?2, ?3)
                 ON CONFLICT (path) DO UPDATE SET size = excluded.size, modified = excluded.modified",
            )?
            .execute(params![
                file.path.as_os_str().as_bytes(),
                file.size,
                file.modified
            ])
            .map(|_| ())
    }

    /// Every file, by path.
    pub fn files(&self) -> rusqlite::Result<Vec<File>> {
        self.db
            .prepare_cached("SELECT path, size, modified FROM files ORDER BY path")?
            .query_map([], |row| {
                Ok(File {
                    path: OsStr::from_bytes(row.get_ref(0)?.as_blob()?).into(),
                    size: row.get(1)?,
                    modified: row.get(2)?,
                })
            })?
            .collect()
    }
}

fn open_with(data_home: &Path, steps: &[Step]) -> Result<Library, Problem> {
    new_enough(rusqlite::version_number())?;
    let dir = dir(data_home);
    // the folder tells what the person listens to: it is made for them alone
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(Problem::Folder)?;
    // one Onda at a time looks for damage, sets aside and changes the form
    let _held = hold(&dir.join("library.lock"))?;
    let path = dir.join("library.db");
    match open_file(&path, steps) {
        Err(Problem::Database(error)) if damaged(&error) => {
            Err(Problem::Damaged(set_aside(&path).map_err(Problem::Folder)?))
        }
        other => other,
    }
}

/// Takes the lock of the opening, which the program that ends gives back by itself.
fn hold(lock: &Path) -> Result<fs::File, Problem> {
    for_the_person_alone(lock)?;
    // a home folder on the network locks only what is open for writing; one that refuses writing, only for reading
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock)
        .or_else(|_| fs::File::open(lock))
        .map_err(Problem::Folder)?;
    let begun = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::Error(error)) => return Err(Problem::Folder(error)),
            Err(fs::TryLockError::WouldBlock) if begun.elapsed() < WAIT => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(Problem::Database(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                    None,
                )));
            }
        }
    }
}

fn new_enough(sqlite: i32) -> Result<(), Problem> {
    if sqlite < OLDEST_SQLITE {
        return Err(Problem::OldSqlite(sqlite));
    }
    Ok(())
}

/// The version of the file, when it is one this program knows.
fn version(db: &Connection, known: i64) -> Result<i64, Problem> {
    let found = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if !(0..=known).contains(&found) {
        return Err(Problem::Newer { found, known });
    }
    Ok(found)
}

fn open_file(path: &Path, steps: &[Step]) -> Result<Library, Problem> {
    for_the_person_alone(path)?;
    let mut db = Connection::open(path)?;
    db.busy_timeout(WAIT)?;
    let known = steps.len() as i64;
    // before anything else: a file of a newer Onda is only looked at
    let found = version(&db, known)?;
    healthy(&db)?;
    if found < known {
        change_form(&mut db, path, steps)?;
    }
    let set_aside = damaged_ones(path)?;
    Ok(Library { db, set_aside })
}

/// Runs the steps the file has not been through, all or none, and keeps a copy of what was there before.
fn change_form(db: &mut Connection, path: &Path, steps: &[Step]) -> Result<(), Problem> {
    let known = steps.len() as i64;
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // it may have been changed while this one waited to write
    let found = version(&change, known)?;
    if found == known {
        return Ok(());
    }
    let copy = path.with_file_name(PASSING_COPY);
    if found > 0 {
        keep_copy(path, &copy)?;
    }
    for step in &steps[found as usize..] {
        step(&change)?;
    }
    change.pragma_update(None, "user_version", known)?;
    // the last thing before the change holds: one that fails adds no copy at every opening
    let kept = free_name(path, &format!("library-version-{found}"));
    if found > 0 {
        fs::rename(&copy, &kept).map_err(Problem::Folder)?;
    }
    change.commit().map_err(|error| {
        // given back, not removed: it is in the way of nothing, and the next attempt makes it anew
        let _ = fs::rename(&kept, &copy);
        Problem::Database(error)
    })
}

/// Makes `path` when it is not there, empty and closed to everyone else: SQLite would let others read it, and
/// gives what it keeps beside it the same permissions.
fn for_the_person_alone(path: &Path) -> Result<(), Problem> {
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(Problem::Folder(error)),
        _ => Ok(()),
    }
}

/// Reads the whole file and says whether it is sound.
fn healthy(db: &Connection) -> rusqlite::Result<()> {
    let found: Vec<String> = db
        .prepare("PRAGMA quick_check")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    if found == ["ok"] {
        return Ok(());
    }
    let said = found.join("\n");
    Err(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(unreached_page(&said).unwrap_or(rusqlite::ffi::SQLITE_CORRUPT)),
        Some(said),
    ))
}

/// The error of a page the check could not read from the disk. SQLite tells it among the damage it found, but
/// a disk that fails is not a broken file. A page of a list is told without the code of the error.
fn unreached_page(said: &str) -> Option<i32> {
    if said.contains("failed to get page") {
        return Some(rusqlite::ffi::SQLITE_IOERR);
    }
    said.split("error code=")
        .skip(1)
        .filter_map(|rest| rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .find(|code: &i32| code & 0xFF != rusqlite::ffi::SQLITE_CORRUPT)
}

/// Copies the database at `path` to `copy`, a passing name: what is there is the rest of an attempt that did not
/// end. The caller holds the right to write, so nobody changes it meanwhile; SQLite copies only through another connection.
fn keep_copy(path: &Path, copy: &Path) -> Result<(), Problem> {
    let clear = || {
        for part in with_companions(copy) {
            match fs::remove_file(&part) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(Problem::Folder(error)),
                _ => {}
            }
        }
        Ok(())
    };
    clear()?;
    for_the_person_alone(copy)?;
    let other = Connection::open(path)?;
    other.busy_timeout(WAIT)?;
    other
        .backup(MAIN_DB, copy, None::<fn(rusqlite::backup::Progress)>)
        .map_err(|error| {
            // half a copy is of no use, and the disk may be full
            let _ = clear();
            Problem::Database(error)
        })
}

/// Whether SQLite says that the file itself is broken, and not that it could not be reached. It may say so in
/// the middle of any query; the next opening then sets the file aside.
pub fn damaged(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

/// `path` and the files SQLite may keep beside it, `path` last.
fn with_companions(path: &Path) -> [PathBuf; 4] {
    ["-journal", "-wal", "-shm", ""].map(|end| {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        name.into()
    })
}

/// The damaged files beside `path`.
fn damaged_ones(path: &Path) -> Result<Vec<PathBuf>, Problem> {
    let mut found = Vec::new();
    for entry in fs::read_dir(path.with_file_name("")).map_err(Problem::Folder)? {
        let entry = entry.map_err(Problem::Folder)?.path();
        let name = entry.file_name().unwrap_or_default().as_bytes();
        if name.starts_with(b"library-damaged-") && name.ends_with(b".db") {
            found.push(entry);
        }
    }
    found.sort();
    Ok(found)
}

/// A name beside `path` that begins with `stem` and that nothing has, nor anything SQLite would keep beside it.
fn free_name(path: &Path, stem: &str) -> PathBuf {
    (1..)
        .map(|n| path.with_file_name(format!("{stem}-{n}.db")))
        .find(|name| {
            with_companions(name)
                .iter()
                .all(|name| name.symlink_metadata().is_err())
        })
        .expect("some number is free")
}

/// Gives the damaged database a name nothing has yet, and says which. What SQLite keeps beside it goes along:
/// it belongs to that file, and left behind it would be written into the new one.
fn set_aside(path: &Path) -> io::Result<PathBuf> {
    // the last word on a disk that fails, whatever SQLite said: then the file stays where it is
    io::copy(&mut fs::File::open(path)?, &mut io::sink())?;
    // it may be the only good one left
    let copy = path.with_file_name(PASSING_COPY);
    if copy.try_exists()? {
        fs::rename(&copy, free_name(path, "library-copy"))?;
    }
    let aside = free_name(path, "library-damaged");
    for (from, to) in with_companions(path).iter().zip(with_companions(&aside)) {
        match fs::rename(from, to) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(aside)
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Seek, SeekFrom, Write},
        os::unix::fs::PermissionsExt,
        process::{Command, Stdio},
        sync::atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    /// A second version for the tests: a new column, filled in for what was there.
    fn added_column(db: &Transaction) -> rusqlite::Result<()> {
        db.execute_batch("ALTER TABLE files ADD COLUMN title TEXT; UPDATE files SET title = 'untitled';")
    }

    const TWO: &[Step] = &[files_table, added_column];

    fn song(name: &str) -> File {
        File {
            path: PathBuf::from("/music").join(name),
            size: 7,
            modified: 1_700_000_000_123_456_789,
        }
    }

    /// The data folder of a person who has one song in the library of version 1.
    fn with_a_song() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        open_with(home.path(), &TWO[..1])
            .unwrap()
            .keep_file(&song("a.flac"))
            .unwrap();
        home
    }

    fn database(home: &Path) -> PathBuf {
        dir(home).join("library.db")
    }

    fn names(home: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir(home))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "library.lock")
            .collect();
        names.sort();
        names
    }

    /// The form of the database, as SQLite keeps it.
    fn form(library: &Library) -> (i64, Vec<String>) {
        let mut tables = library
            .db
            .prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name")
            .unwrap();
        let sql = tables.query_map([], |row| row.get(0)).unwrap();
        (
            version(&library.db, 9).unwrap(),
            sql.map(Result::unwrap).collect(),
        )
    }

    #[test]
    fn a_new_an_older_and_a_current_library_end_in_the_same_form() {
        let new = tempfile::tempdir().unwrap();
        let made = form(&open_with(new.path(), TWO).unwrap());
        assert_eq!(made.0, 2);
        assert_eq!(names(new.path()), ["library.db"], "a new library needs no copy");
        assert_eq!(form(&open_with(new.path(), TWO).unwrap()), made, "opened again");
        assert_eq!(
            names(new.path()),
            ["library.db"],
            "nor does one that is up to date"
        );

        let older = with_a_song();
        let library = open_with(older.path(), TWO).unwrap();
        assert_eq!(form(&library), made);
        assert_eq!(library.files().unwrap(), [song("a.flac")]);
        assert!(library.set_aside.is_empty());
    }

    #[test]
    fn a_copy_of_the_older_library_is_kept_before_it_changes() {
        let home = with_a_song();
        let copy = dir(home.path()).join("library-version-1-1.db");
        // what an attempt that was cut may have left
        fs::write(dir(home.path()).join("library-unfinished.db"), "half a copy").unwrap();
        open_with(home.path(), TWO).unwrap();
        assert_eq!(names(home.path()), ["library-version-1-1.db", "library.db"]);

        // the copy is a library of version 1 that opens
        let other = tempfile::tempdir().unwrap();
        fs::create_dir(dir(other.path())).unwrap();
        fs::copy(&copy, database(other.path())).unwrap();
        let library = open_with(other.path(), &TWO[..1]).unwrap();
        assert_eq!(form(&library).0, 1);
        assert_eq!(library.files().unwrap(), [song("a.flac")]);
    }

    #[test]
    fn a_library_that_cannot_be_copied_does_not_change() {
        let home = with_a_song();
        let earlier = dir(home.path()).join("library-version-1-1.db");
        fs::write(&earlier, "an earlier copy").unwrap();
        // a folder in the place of the copy cannot be removed as a file
        fs::create_dir(dir(home.path()).join("library-unfinished.db")).unwrap();
        let before = fs::read(database(home.path())).unwrap();
        assert!(matches!(open_with(home.path(), TWO), Err(Problem::Folder(_))));
        assert_eq!(fs::read(database(home.path())).unwrap(), before);
        assert_eq!(fs::read(&earlier).unwrap(), b"an earlier copy");
    }

    #[test]
    fn a_copy_never_takes_the_place_of_an_earlier_one() {
        let home = with_a_song();
        open_with(home.path(), TWO).unwrap();
        // the library is damaged, and an older Onda begins an empty one in the old form
        fs::write(
            database(home.path()),
            "not a database, and longer than a header".repeat(40),
        )
        .unwrap();
        assert!(matches!(open_with(home.path(), TWO), Err(Problem::Damaged(_))));
        open_with(home.path(), &TWO[..1]).unwrap();
        open_with(home.path(), TWO).unwrap();
        assert_eq!(
            names(home.path()),
            [
                "library-damaged-1.db",
                "library-version-1-1.db",
                "library-version-1-2.db",
                "library.db"
            ]
        );
        let songs = |name: &str| -> i64 {
            Connection::open(dir(home.path()).join(name))
                .unwrap()
                .query_row("SELECT count(*) FROM files", [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(songs("library-version-1-1.db"), 1, "the only good copy");
        assert_eq!(songs("library-version-1-2.db"), 0);
    }

    #[test]
    fn a_change_that_always_fails_does_not_heap_up_copies() {
        let home = with_a_song();
        for _ in 0..3 {
            assert!(open_with(home.path(), &[files_table, runs_out_of_room]).is_err());
        }
        assert_eq!(names(home.path()), ["library-unfinished.db", "library.db"]);
    }

    #[test]
    fn a_change_that_cannot_be_kept_leaves_one_copy_at_most() {
        let home = with_a_song();
        // who reads does not stop the steps, only the end of them
        let mut reader = Connection::open(database(home.path())).unwrap();
        let reading = reader.transaction().unwrap();
        version(&reading, 9).unwrap();
        for _ in 0..2 {
            match open_with(home.path(), TWO) {
                Err(Problem::Database(error)) => {
                    assert_eq!(
                        error.sqlite_error_code(),
                        Some(ErrorCode::DatabaseBusy),
                        "{error}"
                    )
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(names(home.path()), ["library-unfinished.db", "library.db"]);
        }
        drop(reading);
        let library = open_with(home.path(), TWO).unwrap();
        assert_eq!(library.files().unwrap(), [song("a.flac")]);
        assert_eq!(names(home.path()), ["library-version-1-1.db", "library.db"]);
    }

    /// Changes far more than SQLite holds in memory, says so, and waits to be killed.
    fn stops_in_the_middle(db: &Transaction) -> rusqlite::Result<()> {
        db.execute_batch(
            "UPDATE files SET size = 0;
             CREATE TABLE filler AS
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 8000)
                 SELECT randomblob(1000) AS bytes FROM n;",
        )?;
        println!("in the middle");
        loop {
            std::thread::park();
        }
    }

    #[test]
    fn a_change_that_is_killed_in_the_middle_leaves_the_library_whole() {
        const HOME: &str = "ONDA_TEST_KILLED_CHANGE";
        if let Some(home) = std::env::var_os(HOME) {
            // the second process: it never comes back from here
            let _ = open_with(Path::new(&home), &[files_table, stops_in_the_middle]);
            return;
        }
        let home = with_a_song();
        let whole = fs::metadata(database(home.path())).unwrap().len();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "--nocapture",
                "library::tests::a_change_that_is_killed_in_the_middle_leaves_the_library_whole",
            ])
            .env(HOME, home.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let said = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .any(|line| line.contains("in the middle"));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(said, "the second process never got to the middle of the change");
        assert!(
            fs::metadata(database(home.path())).unwrap().len() > whole,
            "half the change is in the file already"
        );

        let library = open_with(home.path(), &TWO[..1]).unwrap();
        assert!(library.set_aside.is_empty(), "it is not a damaged library");
        assert_eq!(form(&library).0, 1);
        assert_eq!(library.files().unwrap(), [song("a.flac")]);
        drop(library);
        assert_eq!(form(&open_with(home.path(), TWO).unwrap()).0, 2);
    }

    /// Puts a folder where SQLite keeps what undoes the change: it cannot end the change, nor undo it.
    fn cannot_end(db: &Transaction) -> rusqlite::Result<()> {
        added_column(db)?;
        let journal = format!("{}-journal", db.path().unwrap());
        fs::remove_file(&journal).unwrap();
        fs::create_dir(&journal).unwrap();
        Ok(())
    }

    #[test]
    fn the_good_copy_outlives_a_disk_that_broke_the_library_during_a_change() {
        // at the end of the change, and in the middle of it
        for (step, reason) in [
            (cannot_end as Step, ErrorCode::SystemIoFailure),
            (runs_out_of_room, ErrorCode::DiskFull),
        ] {
            outlives(step, reason);
        }
    }

    fn outlives(step: Step, reason: ErrorCode) {
        let home = with_a_song();
        match open_with(home.path(), &[files_table, step]) {
            Err(Problem::Database(error)) => {
                assert_eq!(error.sqlite_error_code(), Some(reason), "{error}")
            }
            other => panic!("{other:?}"),
        }
        let _ = fs::remove_dir(dir(home.path()).join("library.db-journal"));
        // what the disk left of the library
        fs::write(
            database(home.path()),
            "neither one form nor the other ".repeat(400),
        )
        .unwrap();
        assert!(matches!(open_with(home.path(), TWO), Err(Problem::Damaged(_))));

        // a new library, and later another change of form
        drop(open_with(home.path(), &TWO[..1]).unwrap());
        drop(open_with(home.path(), TWO).unwrap());
        let kept = names(home.path()).into_iter().any(|name| {
            let db = Connection::open(dir(home.path()).join(name)).unwrap();
            let library = Library {
                db,
                set_aside: Vec::new(),
            };
            library.files().is_ok_and(|files| files == [song("a.flac")])
        });
        assert!(
            kept,
            "{reason:?}: no copy with the song: {:?}",
            names(home.path())
        );
    }

    #[test]
    fn a_library_of_a_newer_onda_is_left_as_it_is() {
        let home = with_a_song();
        open_with(home.path(), TWO).unwrap();
        fs::remove_file(dir(home.path()).join("library-version-1-1.db")).unwrap();
        let state = || {
            let meta = fs::metadata(database(home.path())).unwrap();
            (fs::read(database(home.path())).unwrap(), meta.modified().unwrap())
        };
        let before = state();
        match open_with(home.path(), &TWO[..1]) {
            Err(Problem::Newer { found: 2, known: 1 }) => {}
            other => panic!("{other:?}"),
        }
        assert!(state() == before, "the file changed");
        assert_eq!(names(home.path()), ["library.db"]);
    }

    #[test]
    fn a_damaged_library_is_set_aside_whole_and_a_new_one_begins() {
        let home = with_a_song();
        // every page after the first is lost: the file still opens, and its version still reads
        let mut file = fs::OpenOptions::new()
            .write(true)
            .open(database(home.path()))
            .unwrap();
        file.seek(SeekFrom::Start(4096)).unwrap();
        file.write_all(&[0xA5; 8192]).unwrap();
        drop(file);
        let first = fs::read(database(home.path())).unwrap();

        let aside = |n| dir(home.path()).join(format!("library-damaged-{n}.db"));
        match Library::open(home.path()) {
            Err(Problem::Damaged(to)) => assert_eq!(to, aside(1)),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            names(home.path()),
            ["library-damaged-1.db"],
            "no new library took its place unsaid"
        );
        assert!(
            fs::read(aside(1)).unwrap() == first,
            "what was set aside is not what was there"
        );

        // the next opening begins a new one, and still tells of the other
        let library = Library::open(home.path()).unwrap();
        assert_eq!(library.set_aside, [aside(1)]);
        assert_eq!(library.files().unwrap(), []);
        drop(library);

        // a second one, which is no database at all, does not take the place of the first
        fs::write(
            database(home.path()),
            "not a database, and longer than a header".repeat(40),
        )
        .unwrap();
        assert!(matches!(Library::open(home.path()), Err(Problem::Damaged(to)) if to == aside(2)));
        assert!(fs::read(aside(1)).unwrap() == first);
        assert_eq!(
            Library::open(home.path()).unwrap().set_aside,
            [aside(1), aside(2)]
        );
    }

    #[test]
    fn damage_found_in_the_middle_of_the_use_is_told_apart_from_a_file_out_of_reach() {
        let home = with_a_song();
        let library = open_with(home.path(), &TWO[..1]).unwrap();
        let whole = fs::metadata(database(home.path())).unwrap().len() as usize;
        fs::write(database(home.path()), vec![0xA5; whole]).unwrap();
        assert!(damaged(&library.files().unwrap_err()));

        use rusqlite::ffi;
        let said = |code| damaged(&rusqlite::Error::SqliteFailure(ffi::Error::new(code), None));
        assert!(said(ffi::SQLITE_CORRUPT) && said(ffi::SQLITE_NOTADB));
        for code in [
            ffi::SQLITE_BUSY,
            ffi::SQLITE_LOCKED,
            ffi::SQLITE_PERM,
            ffi::SQLITE_READONLY,
            ffi::SQLITE_CANTOPEN,
            ffi::SQLITE_FULL,
            ffi::SQLITE_IOERR,
            ffi::SQLITE_IOERR_READ,
            ffi::SQLITE_IOERR_CORRUPTFS,
        ] {
            assert!(!said(code), "{code}");
        }
        // the check at the opening tells a page it could not read in words, among the damage
        let page = "Tree 2 page 2: unable to get the page. error code=";
        assert_eq!(unreached_page(&format!("{page}11")), None);
        let list = "Freelist: failed to get page 3\nPage 4: never used";
        assert_eq!(unreached_page(list), Some(ffi::SQLITE_IOERR));
        assert_eq!(
            unreached_page("Tree 2 page 2: btreeInitPage() returns error code 11"),
            None
        );
        assert_eq!(
            unreached_page(&format!("{page}11\n{page}266")),
            Some(ffi::SQLITE_IOERR_READ)
        );
    }

    static TIMES: AtomicUsize = AtomicUsize::new(0);

    fn slow_column(db: &Transaction) -> rusqlite::Result<()> {
        TIMES.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(300));
        added_column(db)
    }

    #[test]
    fn two_ondas_change_the_library_once() {
        let home = with_a_song();
        std::thread::scope(|scope| {
            let open = || {
                let library = open_with(home.path(), &[files_table, slow_column]).unwrap();
                assert_eq!(form(&library).0, 2);
            };
            scope.spawn(open);
            scope.spawn(open);
        });
        assert_eq!(TIMES.load(Ordering::SeqCst), 1);
        let copy = Connection::open(dir(home.path()).join("library-version-1-1.db")).unwrap();
        assert_eq!(version(&copy, 9).unwrap(), 1, "the copy is of before the change");
        assert_eq!(names(home.path()), ["library-version-1-1.db", "library.db"]);
    }

    /// Opens the version 1 library, for steps of version 2, while another program is making it `version`.
    fn while_it_becomes(version: i64) -> (tempfile::TempDir, Result<Library, Problem>) {
        let home = with_a_song();
        let mut other = Connection::open(database(home.path())).unwrap();
        let change = other
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        change.pragma_update(None, "user_version", version).unwrap();
        let opened = std::thread::scope(|scope| {
            let opening = scope.spawn(|| open_with(home.path(), TWO));
            std::thread::sleep(Duration::from_millis(300));
            assert!(!opening.is_finished(), "it did not wait");
            change.commit().unwrap();
            opening.join().unwrap()
        });
        (home, opened)
    }

    #[test]
    fn what_changed_during_the_wait_is_seen() {
        // `added_column` did not run, and what is up to date is not copied
        let (home, opened) = while_it_becomes(2);
        assert!(!form(&opened.unwrap()).1[0].contains("title"));
        assert_eq!(names(home.path()), ["library.db"]);

        let (home, opened) = while_it_becomes(3);
        assert!(
            matches!(opened, Err(Problem::Newer { found: 3, known: 2 })),
            "{opened:?}"
        );
        assert_eq!(names(home.path()), ["library.db"]);
    }

    #[test]
    fn one_onda_at_a_time_opens_the_library() {
        let home = with_a_song();
        let lock = dir(home.path()).join("library.lock");
        // open for writing, as the lock of a network folder wants it; or only for reading, when that is all
        assert!(hold(&lock).unwrap().set_len(0).is_ok());
        fs::set_permissions(&lock, fs::Permissions::from_mode(0o400)).unwrap();
        let held = hold(&lock).unwrap();
        let begun = Instant::now();
        assert!(matches!(
            open_with(home.path(), TWO),
            Err(Problem::Database(error)) if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
        ));
        assert!(begun.elapsed() >= WAIT);
        std::thread::scope(|scope| {
            let opening = scope.spawn(|| open_with(home.path(), TWO).unwrap());
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
            assert_eq!(form(&opening.join().unwrap()).0, 2);
        });
    }

    #[test]
    fn a_library_that_another_onda_holds_is_waited_for_and_then_given_up() {
        let home = with_a_song();
        let mut other = Connection::open(database(home.path())).unwrap();
        let held = other
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let begun = Instant::now();
        match open_with(home.path(), TWO) {
            Err(Problem::Database(error)) => {
                assert_eq!(
                    error.sqlite_error_code(),
                    Some(ErrorCode::DatabaseBusy),
                    "{error}"
                )
            }
            other => panic!("{other:?}"),
        }
        assert!(
            (WAIT / 2..WAIT * 5).contains(&begun.elapsed()),
            "{:?}",
            begun.elapsed()
        );
        drop(held);
        assert_eq!(names(home.path()), ["library.db"]);
        assert_eq!(form(&open_with(home.path(), TWO).unwrap()).0, 2);
    }

    #[test]
    fn only_the_person_reads_the_library_and_its_copy() {
        let home = with_a_song();
        open_with(home.path(), TWO).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir(home.path())), 0o700);
        assert_eq!(names(home.path()), ["library-version-1-1.db", "library.db"]);
        for name in names(home.path()) {
            assert_eq!(mode(&dir(home.path()).join(&name)), 0o600, "{name}");
        }
    }

    #[test]
    fn what_sqlite_keeps_beside_a_damaged_library_goes_along() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("library.db");
        for end in ["", "-journal", "-wal", "-shm"] {
            fs::write(
                home.path().join(format!("library.db{end}")),
                format!("damaged{end}"),
            )
            .unwrap();
        }
        // a name of which only the journal is left is taken too
        fs::write(home.path().join("library-damaged-1.db-journal"), "of another").unwrap();
        let aside = set_aside(&path).unwrap();
        assert_eq!(aside, home.path().join("library-damaged-2.db"));
        let read = |name: &str| fs::read_to_string(home.path().join(name)).unwrap();
        for end in ["", "-journal", "-wal", "-shm"] {
            assert_eq!(
                read(&format!("library-damaged-2.db{end}")),
                format!("damaged{end}")
            );
        }
        assert_eq!(read("library-damaged-1.db-journal"), "of another");
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 5);
    }

    #[test]
    fn a_file_the_disk_does_not_give_back_is_not_set_aside() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("library.db");
        // it opens, and reading it is an error of the kind a failing disk gives
        std::os::unix::fs::symlink("/proc/self/mem", &path).unwrap();
        assert!(set_aside(&path).is_err());
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
        assert!(path.symlink_metadata().is_ok());
    }

    #[test]
    fn a_folder_that_refuses_writing_is_a_reason_and_loses_nothing() {
        let refuse = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();

        let empty = tempfile::tempdir().unwrap();
        refuse(empty.path(), 0o500);
        if fs::write(empty.path().join("probe"), "").is_ok() {
            eprintln!("skipped: no folder refuses writing to root");
            return;
        }
        let made = Library::open(empty.path());
        refuse(empty.path(), 0o700);
        assert!(matches!(made, Err(Problem::Folder(_))), "{made:?}");

        let home = with_a_song();
        let before = fs::read(database(home.path())).unwrap();
        refuse(&dir(home.path()), 0o500);
        let changed = open_with(home.path(), TWO);
        // one that needs no change is still read
        let read = open_with(home.path(), &TWO[..1]).map(|library| library.files().unwrap());
        let written = open_with(home.path(), &TWO[..1])
            .unwrap()
            .keep_file(&song("b.flac"));
        refuse(&dir(home.path()), 0o700);
        assert!(matches!(changed, Err(Problem::Folder(_))), "{changed:?}");
        assert_eq!(read.unwrap(), [song("a.flac")]);
        assert!(written.is_err());
        assert_eq!(names(home.path()), ["library.db"]);
        assert!(fs::read(database(home.path())).unwrap() == before);
    }

    /// Runs out of room, as on a full disk: SQLite gives the same error for its own limit.
    fn runs_out_of_room(db: &Transaction) -> rusqlite::Result<()> {
        db.pragma_update_and_check(None, "max_page_count", 1, |_| Ok(()))?;
        db.execute_batch("UPDATE files SET size = 0; CREATE TABLE more (x BLOB); INSERT INTO more VALUES (zeroblob(99999));")
    }

    #[test]
    fn a_change_on_a_full_disk_is_a_reason_and_loses_nothing() {
        let home = with_a_song();
        match open_with(home.path(), &[files_table, runs_out_of_room]) {
            Err(Problem::Database(error)) => {
                assert_eq!(error.sqlite_error_code(), Some(ErrorCode::DiskFull), "{error}")
            }
            other => panic!("{other:?}"),
        }
        let library = open_with(home.path(), &TWO[..1]).unwrap();
        assert!(library.set_aside.is_empty());
        assert_eq!(library.files().unwrap(), [song("a.flac")]);
    }

    #[test]
    fn a_path_that_is_not_text_comes_back_byte_for_byte() {
        let home = tempfile::tempdir().unwrap();
        // the folder of the library may have such a name too
        let home = home.path().join(OsStr::from_bytes(b"dados \xE9\xFF"));
        let library = Library::open(&home).unwrap();
        let odd = File {
            path: OsStr::from_bytes(b"/m\xFAsica/\xC3\x28 \n%'.mp3").into(),
            ..song("")
        };
        library.keep_file(&odd).unwrap();
        library
            .keep_file(&File {
                size: 8,
                ..odd.clone()
            })
            .unwrap();
        drop(library);
        let files = Library::open(&home).unwrap().files().unwrap();
        assert_eq!(
            files,
            [File {
                size: 8,
                ..odd.clone()
            }]
        );
        assert_eq!(
            files[0].path.as_os_str().as_bytes(),
            odd.path.as_os_str().as_bytes()
        );
    }

    #[test]
    fn an_sqlite_older_than_the_library_needs_is_refused() {
        assert!(matches!(
            new_enough(3_045_001),
            Err(Problem::OldSqlite(3_045_001))
        ));
        assert!(new_enough(3_045_003).is_ok());
        assert!(
            new_enough(rusqlite::version_number()).is_ok(),
            "the one in use here"
        );
    }
}
