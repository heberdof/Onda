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
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs::{self, DirBuilder, OpenOptions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};

use onda_exclusivo::Span;
use rusqlite::{Connection, ErrorCode, MAIN_DB, Transaction, TransactionBehavior, params};

use crate::{probe::Info, track::Track};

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
const STEPS: &[Step] = &[
    files_table,
    presence_of_files,
    folders_table,
    names_lost,
    fila_tables,
];

fn files_table(db: &Transaction) -> rusqlite::Result<()> {
    // the path as bytes: a file name need not be text
    db.execute_batch(
        "CREATE TABLE files (
             id INTEGER PRIMARY KEY,
             path BLOB NOT NULL UNIQUE,
             size INTEGER NOT NULL,
             modified INTEGER NOT NULL,
             device INTEGER NOT NULL,
             inode INTEGER NOT NULL,
             created INTEGER,
             added INTEGER NOT NULL,
             state TEXT NOT NULL,
             failure TEXT,
             deaths INTEGER NOT NULL DEFAULT 0
         ) STRICT;
         CREATE TABLE tracks (
             id INTEGER PRIMARY KEY,
             file INTEGER NOT NULL REFERENCES files (id) ON DELETE CASCADE,
             place INTEGER NOT NULL,
             sound BLOB NOT NULL,
             starts INTEGER,
             ends INTEGER,
             title TEXT NOT NULL,
             artist TEXT NOT NULL,
             album TEXT NOT NULL,
             album_artist TEXT NOT NULL,
             number INTEGER,
             disc INTEGER,
             year INTEGER,
             duration INTEGER,
             format TEXT NOT NULL,
             video INTEGER NOT NULL,
             UNIQUE (file, place)
         ) STRICT;",
    )
}

fn presence_of_files(db: &Transaction) -> rusqlite::Result<()> {
    db.execute_batch("ALTER TABLE files ADD COLUMN presence TEXT NOT NULL DEFAULT 'here'")
}

fn folders_table(db: &Transaction) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE folders (
             id INTEGER PRIMARY KEY,
             path BLOB NOT NULL,
             inode INTEGER NOT NULL,
             created INTEGER,
             parent INTEGER REFERENCES folders (id),
             apart INTEGER NOT NULL
         ) STRICT;
         ALTER TABLE files ADD COLUMN folder INTEGER REFERENCES folders (id);",
    )
}

/// A file that is gone and whose name another one has now keeps it here, and has a path that no file can have.
fn names_lost(db: &Transaction) -> rusqlite::Result<()> {
    db.execute_batch("ALTER TABLE files ADD COLUMN lost BLOB")
}

/// The Fila as it was left: its songs, wherever their files are, and where it was in them.
fn fila_tables(db: &Transaction) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE fila (
             place INTEGER PRIMARY KEY,
             sound BLOB NOT NULL,
             starts INTEGER,
             ends INTEGER,
             title TEXT NOT NULL,
             artist TEXT NOT NULL,
             album TEXT NOT NULL,
             duration INTEGER,
             format TEXT NOT NULL,
             video INTEGER NOT NULL,
             known INTEGER NOT NULL,
             turn INTEGER
         ) STRICT;
         CREATE TABLE fila_now (
             one INTEGER PRIMARY KEY CHECK (one = 1),
             list INTEGER NOT NULL,
             current INTEGER,
             position INTEGER NOT NULL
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
    /// The newest version of the file that this program knows.
    known: i64,
    /// The damaged files that were set aside in this and in earlier times, still there: playlists may be in them.
    pub set_aside: Vec<PathBuf>,
}

/// A file of the library, as the disk tells it. Of a cue sheet, the size and the date are of it and its sound files
/// together: one that changes makes it another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: PathBuf,
    pub size: i64,
    /// When it was last changed, in nanoseconds since 1970.
    pub modified: i64,
    /// The disk it is on and its number there, which it keeps under another name. The number of a disk may be another
    /// each time the computer starts, and that of a file is given to another one once it is gone: `created` tells
    /// those apart, where the disk keeps it.
    pub device: i64,
    pub inode: i64,
    pub created: Option<i64>,
}

impl File {
    pub fn of(path: &Path, meta: &fs::Metadata) -> Self {
        Self {
            path: path.to_owned(),
            size: meta.size() as i64,
            modified: meta
                .mtime()
                .saturating_mul(1_000_000_000)
                .saturating_add(meta.mtime_nsec()),
            device: meta.dev() as i64,
            inode: meta.ino() as i64,
            created: meta
                .created()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|time| time.as_nanos() as i64),
        }
    }

    /// Whether what is in it did not change since `before`, as far as its size and date tell.
    pub fn is_as_it_was(&self, before: &File) -> bool {
        (self.size, self.modified) == (before.size, before.modified)
    }

    /// The same for all the names of one file.
    pub fn identity(&self) -> (i64, i64, Option<i64>) {
        (self.device, self.inode, self.created)
    }
}

/// A folder as it was when songs were found in it. One with another number or date at the same path is another one: the
/// place of a disk that is not connected is not the folder of its songs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Folder {
    pub path: PathBuf,
    pub inode: i64,
    pub created: Option<i64>,
    /// The row of the folder it was in, if that one was of the library too.
    pub parent: Option<i64>,
    /// It was on another disk than the folder it was in.
    pub apart: bool,
}

/// How the last reading of a file went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// It is being read, or was when Onda ended.
    Reading,
    Read,
    /// The fault is its own: not read again until it changes.
    Bad,
    /// Not read, and it may not be its fault: read again the next time.
    Again,
}

const STATES: [(State, &str); 4] = [
    (State::Reading, "reading"),
    (State::Read, "read"),
    (State::Bad, "bad"),
    (State::Again, "again"),
];

/// Whether a file is where it was. None of these takes it out of the database: a playlist may name its songs, and they
/// are the same songs when it is there again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Here,
    /// Not known to be deleted: its folder is missing, empty or out of reach, as when a disk is not connected. The
    /// songs stay in the library.
    Away,
    /// Its folder was read and it is not there, or a cue sheet describes it: its songs leave the library.
    Gone,
}

const PRESENCES: [(Presence, &str); 3] = [
    (Presence::Here, "here"),
    (Presence::Away, "away"),
    (Presence::Gone, "gone"),
];

/// The word of the database for `value`.
fn word<T: PartialEq>(words: &[(T, &'static str)], value: &T) -> &'static str {
    let found = words.iter().find(|(one, _)| one == value);
    found.expect("every one has a word").1
}

/// What is known of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    /// The number of its row, which it keeps.
    pub id: i64,
    pub file: File,
    /// Its path is the one it had, and is of another file now.
    pub lost: bool,
    /// When it came to the library, in nanoseconds since 1970.
    pub added: i64,
    pub state: State,
    /// Why it was not read, as [`Unread::why`].
    pub failure: Option<String>,
    pub presence: Presence,
    /// The row of the folder it was last found in.
    pub folder: Option<i64>,
}

/// Why a file was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    /// Whether it is worth another try with nothing changing in the file.
    pub again: bool,
    /// The kind of failure, a word of the program and never of the person's language: the window makes the sentence.
    pub why: String,
}

impl Unread {
    pub fn again(why: &str) -> Self {
        Self {
            again: true,
            why: why.to_owned(),
        }
    }

    pub fn bad(why: &str) -> Self {
        Self {
            again: false,
            why: why.to_owned(),
        }
    }
}

/// A song or a video of the library.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Song {
    /// The file with its sound: the one it was found as, or the one a cue sheet names.
    pub sound: PathBuf,
    /// Where it starts and ends in that file, when it is a song of a cue sheet.
    pub cue: Option<Span>,
    /// Empty for a song that its cue sheet does not name.
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub number: Option<u32>,
    pub disc: Option<u32>,
    pub year: Option<i32>,
    /// In nanoseconds.
    pub duration: Option<u64>,
    pub format: String,
    pub video: bool,
    /// Its file is out of reach for now ([`Presence::Away`]).
    pub away: bool,
}

/// A song as the library keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// Its file and its place there: the same one when the file is read again.
    pub id: (i64, i64),
    /// When its file came to the library, in nanoseconds since 1970.
    pub added: i64,
    pub song: Song,
}

impl Song {
    /// `track`, with what its file says and a track does not carry.
    pub fn of(track: Track, info: &Info) -> Self {
        Self {
            sound: track.path,
            cue: track.cue,
            title: track.title,
            artist: track.artist,
            album: track.album,
            album_artist: info.album_artist.clone(),
            number: info.number,
            disc: info.disc,
            year: info.year,
            duration: track.duration,
            format: track.format,
            video: track.video,
            away: false,
        }
    }
}

/// The Fila as it is kept from one session to the next.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeptFila {
    pub tracks: Vec<Track>,
    /// The order they play in, with the shuffle on; empty with it off.
    pub order: Vec<usize>,
    pub current: Option<usize>,
    /// Where the current one was, in nanoseconds.
    pub position: u64,
}

/// What the reading of a file gave.
#[derive(Debug)]
pub struct Done {
    pub path: PathBuf,
    pub songs: Result<Vec<Song>, Unread>,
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

    /// The same, for whoever has nobody to tell of a damaged file: it stays where it is, for `open`.
    pub fn open_unless_damaged(data_home: &Path) -> Result<Library, Problem> {
        let (path, _held) = begin(data_home)?;
        open_file(&path, STEPS)
    }

    /// Keeps the whole Fila in the place of the one there was. `list` is the number of this writing of it.
    pub fn keep_fila(&mut self, fila: &KeptFila, list: i64) -> Result<(), Problem> {
        let mut turns = vec![None; fila.tracks.len()];
        for (turn, &at) in fila.order.iter().enumerate() {
            turns[at] = Some(turn as i64);
        }
        let change = self.change()?;
        change.execute("DELETE FROM fila", [])?;
        let mut add = change.prepare(
            "INSERT INTO fila (place, sound, starts, ends, title, artist, album, duration, format, video, known, turn)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        )?;
        for (at, (track, turn)) in fila.tracks.iter().zip(turns).enumerate() {
            add.execute(params![
                at as i64,
                bytes(&track.path),
                track.cue.map(|span| span.from as i64),
                track.cue.and_then(|span| span.to).map(|to| to as i64),
                track.title,
                track.artist,
                track.album,
                track.duration.map(|length| length as i64),
                track.format,
                track.video,
                track.read || track.of_library,
                turn,
            ])?;
        }
        drop(add);
        change.execute(
            "INSERT OR REPLACE INTO fila_now (one, list, current, position) VALUES (1, ?1, ?2, ?3)",
            params![list, fila.current.map(|at| at as i64), fila.position as i64],
        )?;
        Ok(change.commit()?)
    }

    /// Keeps where the Fila is. Not done, and false, when the one kept is not the writing `list`: another Onda
    /// wrote its own.
    pub fn keep_place(&mut self, current: Option<usize>, position: u64, list: i64) -> Result<bool, Problem> {
        let change = self.change()?;
        let kept = change.execute(
            "UPDATE fila_now SET current = ?1, position = ?2 WHERE list = ?3",
            params![current.map(|at| at as i64), position as i64, list],
        )?;
        change.commit()?;
        Ok(kept > 0)
    }

    /// The Fila that was kept, empty when there is none. What it says of itself may be wrong: whoever takes it looks.
    pub fn fila(&self) -> rusqlite::Result<KeptFila> {
        let mut turns = Vec::new();
        let tracks = self
            .db
            .prepare_cached(
                "SELECT sound, starts, ends, title, artist, album, duration, format, video, known, turn
                 FROM fila ORDER BY place",
            )?
            .query_map([], |row| {
                if let Some(turn) = row.get::<_, Option<i64>>(10)? {
                    turns.push((turn, turns.len()));
                }
                let (starts, ends): (Option<i64>, Option<i64>) = (row.get(1)?, row.get(2)?);
                Ok(Track {
                    title: row.get(3)?,
                    artist: row.get(4)?,
                    album: row.get(5)?,
                    duration: row.get::<_, Option<i64>>(6)?.map(|length| length as u64),
                    format: row.get(7)?,
                    video: row.get(8)?,
                    // the file is read again only when it plays or is on the screen
                    of_library: row.get(9)?,
                    cue: starts.map(|from| Span {
                        from: from as u64,
                        to: ends.map(|to| to as u64),
                    }),
                    ..Track::from_path(&path_of(row, 0)?)
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        turns.sort_unstable();
        let now = self
            .db
            .prepare_cached("SELECT current, position FROM fila_now")?
            .query_map([], |row| {
                Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, i64>(1)?))
            })?
            .next()
            .transpose()?;
        let (current, position) = now.unwrap_or_default();
        Ok(KeptFila {
            tracks,
            order: turns.into_iter().map(|(_, at)| at).collect(),
            current: current.and_then(|at| usize::try_from(at).ok()),
            position: u64::try_from(position).unwrap_or(0),
        })
    }

    /// Begins a change. Each one comes through here: a newer Onda may have changed the form of the file since this one
    /// opened it, and then nothing is written.
    fn change(&mut self) -> Result<Transaction<'_>, Problem> {
        let change = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        version(&change, self.known)?;
        Ok(change)
    }

    /// Keeps what the reading of a file gave, and marks the next one as being read: together, for a write is what
    /// takes long. The mark stays there if Onda dies of that file.
    pub fn turn(
        &mut self,
        done: Option<&Done>,
        next: Option<(&File, Option<i64>)>,
        now: i64,
    ) -> Result<(), Problem> {
        let change = self.change()?;
        if let Some(done) = done {
            finish(&change, done)?;
        }
        if let Some((file, folder)) = next {
            // one that changed is another file, and what the one before it did to Onda does not count
            change
                .prepare_cached(
                    "INSERT INTO files (path, size, modified, device, inode, created, added, state, folder)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'reading', ?8)
                     ON CONFLICT (path) DO UPDATE SET
                         deaths = iif(size = excluded.size AND modified = excluded.modified, deaths, 0),
                         size = excluded.size, modified = excluded.modified, device = excluded.device,
                         inode = excluded.inode, created = excluded.created, state = 'reading', failure = NULL,
                         folder = excluded.folder",
                )?
                .execute(params![
                    bytes(&file.path),
                    file.size,
                    file.modified,
                    file.device,
                    file.inode,
                    file.created,
                    now,
                    folder
                ])?;
        }
        Ok(change.commit()?)
    }

    /// Takes back the mark of the file being read, and what counted against it: it was not read, and did nothing wrong.
    pub fn take_back(&mut self) -> Result<(), Problem> {
        let change = self.change()?;
        change.execute(
            "UPDATE files SET state = 'again', deaths = 0 WHERE state = 'reading'",
            [],
        )?;
        Ok(change.commit()?)
    }

    /// The files that were being read when Onda ended without a word: they are not to be read this time. One gets
    /// another chance the next time (the computer may have lost its power), and none after that until it changes.
    pub fn count_deaths(&mut self) -> Result<HashSet<PathBuf>, Problem> {
        let change = self.change()?;
        let deadly = change
            .prepare("SELECT path FROM files WHERE state = 'reading'")?
            .query_map([], |row| path_of(row, 0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        if !deadly.is_empty() {
            change.execute(
                "UPDATE files SET state = iif(deaths > 0, 'bad', 'again'), deaths = deaths + 1, failure = 'deadly'
                 WHERE state = 'reading'",
                [],
            )?;
        }
        change.commit()?;
        Ok(deadly)
    }

    /// Every folder that songs were found in, by its row.
    pub fn folders(&self) -> rusqlite::Result<HashMap<i64, Folder>> {
        folders_in(&self.db)
    }

    /// Keeps `folders`, each after the one it is in, which is told by its place among them. Gives their rows.
    pub fn keep_folders(&mut self, folders: &[(Folder, Option<usize>)]) -> Result<Vec<i64>, Problem> {
        let change = self.change()?;
        // those of no file any more go, and so in time the ones they were in
        change.execute(
            "DELETE FROM folders WHERE id NOT IN (SELECT folder FROM files WHERE folder IS NOT NULL)
                 AND id NOT IN (SELECT parent FROM folders WHERE parent IS NOT NULL)",
            [],
        )?;
        let known = folders_in(&change)?;
        let mut rows: HashMap<Folder, i64> = known.into_iter().map(|(id, folder)| (folder, id)).collect();
        let mut ids: Vec<i64> = Vec::with_capacity(folders.len());
        for (folder, within) in folders {
            let folder = Folder {
                parent: within.map(|within| ids[within]),
                ..folder.clone()
            };
            let id = match rows.get(&folder) {
                Some(id) => *id,
                None => {
                    change
                        .prepare_cached(
                            "INSERT INTO folders (path, inode, created, parent, apart) VALUES (?1, ?2, ?3, ?4, ?5)",
                        )?
                        .execute(params![
                            bytes(&folder.path),
                            folder.inode,
                            folder.created,
                            folder.parent,
                            folder.apart
                        ])?;
                    let id = change.last_insert_rowid();
                    rows.insert(folder, id);
                    id
                }
            };
            ids.push(id);
        }
        change.commit()?;
        Ok(ids)
    }

    /// Keeps what the look at the folders told of these files: their paths, numbers, states and presence as they are
    /// now. A file with another name keeps its songs.
    pub fn tidy(&mut self, changed: &[Known]) -> Result<(), Problem> {
        // a path that no file can have, and no other row
        let none = |known: &Known| format!("\0{}", known.id).into_bytes();
        let change = self.change()?;
        // files may have changed names among them: first each one leaves its own
        for known in changed {
            change
                .prepare_cached("UPDATE files SET path = ?2 WHERE id = ?1")?
                .execute(params![known.id, none(known)])?;
        }
        for known in changed {
            let (file, path) = (&known.file, bytes(&known.file.path));
            let none = none(known);
            change
                .prepare_cached(
                    "UPDATE files SET path = ?2, device = ?3, inode = ?4, created = ?5, state = ?6, presence = ?7,
                         folder = ?8, lost = ?9
                     WHERE id = ?1",
                )?
                .execute(params![
                    known.id,
                    if known.lost { &none } else { path },
                    file.device,
                    file.inode,
                    file.created,
                    word(&STATES, &known.state),
                    word(&PRESENCES, &known.presence),
                    known.folder,
                    known.lost.then_some(path),
                ])?;
            // the songs of a sheet are in other files, and have a place in them
            change
                .prepare_cached("UPDATE tracks SET sound = ?2 WHERE file = ?1 AND starts IS NULL")?
                .execute(params![known.id, path])?;
        }
        Ok(change.commit()?)
    }

    /// The songs of the files that are in none of `folders` leave the library: they are of a folder that was taken out of
    /// it. They stay in the database, and are the same songs when it is there again.
    pub fn leave_all_but(&mut self, folders: &[PathBuf]) -> Result<(), Problem> {
        let change = self.change()?;
        let known = known_in(&change)?;
        let out = known
            .iter()
            .filter(|known| known.presence != Presence::Gone && !is_in(&known.file.path, folders));
        let mut out = out.peekable();
        if out.peek().is_none() {
            return Ok(());
        }
        for known in out {
            change
                .prepare_cached("UPDATE files SET presence = 'gone' WHERE id = ?1")?
                .execute([known.id])?;
        }
        Ok(change.commit()?)
    }

    /// Every file, by path; first those that lost theirs.
    pub fn known(&self) -> rusqlite::Result<Vec<Known>> {
        known_in(&self.db)
    }

    /// Every song of the library, by the path of the file it was found as and its place there: not those of a file that
    /// is gone.
    pub fn songs(&self) -> rusqlite::Result<Vec<Song>> {
        Ok(self.kept()?.into_iter().map(|kept| kept.song).collect())
    }

    /// The same, with what tells each apart and when it came.
    pub fn kept(&self) -> rusqlite::Result<Vec<Kept>> {
        self.db
            .prepare_cached(
                "SELECT sound, starts, ends, title, artist, album, album_artist, number, disc, year, duration,
                        format, video, presence = 'away', files.id, place, added
                 FROM tracks JOIN files ON files.id = tracks.file WHERE presence != 'gone' ORDER BY path, place",
            )?
            .query_map([], |row| {
                let starts: Option<i64> = row.get(1)?;
                let ends: Option<i64> = row.get(2)?;
                let song = Song {
                    sound: path_of(row, 0)?,
                    cue: starts.map(|from| Span {
                        from: from as u64,
                        to: ends.map(|to| to as u64),
                    }),
                    title: row.get(3)?,
                    artist: row.get(4)?,
                    album: row.get(5)?,
                    album_artist: row.get(6)?,
                    number: row.get(7)?,
                    disc: row.get(8)?,
                    year: row.get(9)?,
                    duration: row.get::<_, Option<i64>>(10)?.map(|length| length as u64),
                    format: row.get(11)?,
                    video: row.get(12)?,
                    away: row.get(13)?,
                };
                Ok(Kept {
                    id: (row.get(14)?, row.get(15)?),
                    added: row.get(16)?,
                    song,
                })
            })?
            .collect()
    }
}

fn folders_in(db: &Connection) -> rusqlite::Result<HashMap<i64, Folder>> {
    db.prepare_cached("SELECT id, path, inode, created, parent, apart FROM folders")?
        .query_map([], |row| {
            let folder = Folder {
                path: path_of(row, 1)?,
                inode: row.get(2)?,
                created: row.get(3)?,
                parent: row.get(4)?,
                apart: row.get(5)?,
            };
            Ok((row.get(0)?, folder))
        })?
        .collect()
}

fn known_in(db: &Connection) -> rusqlite::Result<Vec<Known>> {
    db
        .prepare_cached(
            "SELECT coalesce(lost, path), size, modified, device, inode, created, added, state, failure, presence,
                    id, lost IS NOT NULL, folder
             FROM files ORDER BY path",
        )?
        .query_map([], |row| {
            let state: String = row.get(7)?;
            let presence: String = row.get(9)?;
            Ok(Known {
                id: row.get(10)?,
                lost: row.get(11)?,
                file: File {
                    path: path_of(row, 0)?,
                    size: row.get(1)?,
                    modified: row.get(2)?,
                    device: row.get(3)?,
                    inode: row.get(4)?,
                    created: row.get(5)?,
                },
                added: row.get(6)?,
                state: STATES
                    .iter()
                    .find(|(_, name)| *name == state)
                    .map_or(State::Again, |(state, _)| *state),
                failure: row.get(8)?,
                presence: PRESENCES
                    .iter()
                    .find(|(_, name)| *name == presence)
                    .map_or(Presence::Away, |(presence, _)| *presence),
                folder: row.get(12)?,
            })
        })?
        .collect()
}

/// Whether `path` is in one of `folders`.
pub fn is_in(path: &Path, folders: &[PathBuf]) -> bool {
    folders.iter().any(|folder| path.starts_with(folder))
}

fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

fn path_of(row: &rusqlite::Row, column: usize) -> rusqlite::Result<PathBuf> {
    Ok(OsStr::from_bytes(row.get_ref(column)?.as_blob()?).into())
}

fn finish(change: &Transaction, done: &Done) -> rusqlite::Result<()> {
    let (state, failure) = match &done.songs {
        Ok(_) => ("read", None),
        Err(unread) if unread.again => ("again", Some(&unread.why)),
        Err(unread) => ("bad", Some(&unread.why)),
    };
    let id: i64 = change
        .prepare_cached("UPDATE files SET state = ?2, failure = ?3, deaths = 0 WHERE path = ?1 RETURNING id")?
        .query_row(params![bytes(&done.path), state, failure], |row| row.get(0))?;
    let songs: &[Song] = match &done.songs {
        Ok(songs) => songs,
        // the songs of a file out of reach stay
        Err(unread) if unread.again => return Ok(()),
        Err(_) => &[],
    };
    for (place, song) in songs.iter().enumerate() {
        // the row stays the same one: a playlist may name it
        change
            .prepare_cached(
                "INSERT INTO tracks (file, place, sound, starts, ends, title, artist, album, album_artist, number,
                     disc, year, duration, format, video)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT (file, place) DO UPDATE SET sound = excluded.sound, starts = excluded.starts,
                     ends = excluded.ends, title = excluded.title, artist = excluded.artist, album = excluded.album,
                     album_artist = excluded.album_artist, number = excluded.number, disc = excluded.disc,
                     year = excluded.year, duration = excluded.duration, format = excluded.format,
                     video = excluded.video",
            )?
            .execute(params![
                id,
                place as i64,
                bytes(&song.sound),
                song.cue.map(|span| span.from as i64),
                song.cue.and_then(|span| span.to).map(|to| to as i64),
                song.title,
                song.artist,
                song.album,
                song.album_artist,
                song.number,
                song.disc,
                song.year,
                song.duration.map(|length| length as i64),
                song.format,
                song.video,
            ])?;
    }
    change
        .prepare_cached("DELETE FROM tracks WHERE file = ?1 AND place >= ?2")?
        .execute(params![id, songs.len() as i64])
        .map(|_| ())
}

/// Where the library is, in a folder that is there, and the lock of its opening.
fn begin(data_home: &Path) -> Result<(PathBuf, fs::File), Problem> {
    new_enough(rusqlite::version_number())?;
    let dir = dir(data_home);
    // the folder tells what the person listens to: it is made for them alone
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(Problem::Folder)?;
    // one Onda at a time looks for damage, sets aside and changes the form
    let held = hold(&dir.join("library.lock"))?;
    Ok((dir.join("library.db"), held))
}

fn open_with(data_home: &Path, steps: &[Step]) -> Result<Library, Problem> {
    let (path, _held) = begin(data_home)?;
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
    // the songs of a file go with it: SQLite asks for this in each opening
    db.pragma_update(None, "foreign_keys", true)?;
    // and what is deleted is wiped from the file, also where SQLite was not built to do it
    db.pragma_update(None, "secure_delete", true)?;
    let known = steps.len() as i64;
    // before anything else: a file of a newer Onda is only looked at
    let found = version(&db, known)?;
    healthy(&mut db, path)?;
    if found < known {
        change_form(&mut db, path, steps)?;
    }
    let set_aside = damaged_ones(path)?;
    Ok(Library { db, known, set_aside })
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

/// Reads the whole file and says whether it is sound. Indexes that do not tell what their tables have are made again:
/// the songs are whole, and only a change of one of them would find it out, every time. What was there is kept in a
/// copy: when it is the table that is wrong, the index had what is right.
fn healthy(db: &mut Connection, path: &Path) -> Result<(), Problem> {
    let Err(found) = check(db, "PRAGMA integrity_check") else {
        return Ok(());
    };
    if !damaged(&found) {
        return Err(found.into());
    }
    // all but the indexes against their tables
    check(db, "PRAGMA quick_check")?;
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let copy = path.with_file_name("library-unrepaired.db");
    keep_copy(path, &copy)?;
    let made = change
        .execute_batch("REINDEX")
        .and_then(|()| check(&change, "PRAGMA integrity_check"));
    if let Err(error) = made {
        // the file stays as it was, and the copy has nothing more to tell
        let _ = fs::remove_file(&copy);
        return Err(match error.sqlite_error_code() {
            // the same file is there twice, which the index was there to refuse
            Some(ErrorCode::ConstraintViolation) => found.into(),
            _ => error.into(),
        });
    }
    let kept = free_name(path, "library-before-repair");
    fs::rename(&copy, &kept).map_err(Problem::Folder)?;
    change.commit().map_err(|error| {
        // the next attempt makes it anew
        let _ = fs::rename(&kept, &copy);
        Problem::Database(error)
    })
}

fn check(db: &Connection, how: &str) -> rusqlite::Result<()> {
    let found: Vec<String> = db
        .prepare(how)?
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

impl Problem {
    /// Itself, or [`Problem::Damaged`] when it is of a file that turned out to be broken while it was used: it is
    /// opened again here, which sets it aside. The library that found it has to be closed.
    pub fn or_damaged(self, data_home: &Path) -> Self {
        match self {
            Problem::Database(error) if damaged(&error) => match Library::open(data_home) {
                Err(found @ Problem::Damaged(_)) => found,
                _ => Problem::Database(error),
            },
            other => other,
        }
    }
}

/// Whether SQLite says that the file itself is broken, and not that it could not be reached. It may say so in
/// the middle of any query; the next opening then sets the file aside (see [`Problem::or_damaged`]).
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
            device: 1,
            inode: 2,
            created: None,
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

    /// Only the files, without what the reading of them gave.
    impl Library {
        fn keep_file(&mut self, file: &File) -> rusqlite::Result<()> {
            self.db
                .execute(
                    "INSERT INTO files (path, size, modified, device, inode, created, added, state)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 'reading')
                     ON CONFLICT (path) DO UPDATE SET size = excluded.size",
                    params![
                        bytes(&file.path),
                        file.size,
                        file.modified,
                        file.device,
                        file.inode,
                        file.created
                    ],
                )
                .map(|_| ())
        }

        fn files(&self) -> rusqlite::Result<Vec<File>> {
            self.db
                .prepare("SELECT path, size, modified, device, inode, created FROM files ORDER BY path")?
                .query_map([], |row| {
                    Ok(File {
                        path: path_of(row, 0)?,
                        size: row.get(1)?,
                        modified: row.get(2)?,
                        device: row.get(3)?,
                        inode: row.get(4)?,
                        created: row.get(5)?,
                    })
                })?
                .collect()
        }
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
    fn each_write_is_whole_on_the_disk_before_the_next_thing_is_done() {
        let home = tempfile::tempdir().unwrap();
        let library = Library::open(home.path()).unwrap();
        let ask = |what: &str| {
            library
                .db
                .pragma_query_value(None, what, |row| row.get::<_, rusqlite::types::Value>(0))
        };
        // 2 is FULL: a cut of the power takes only what was not written yet
        assert_eq!(ask("synchronous").unwrap(), rusqlite::types::Value::Integer(2));
        assert_eq!(
            ask("journal_mode").unwrap(),
            rusqlite::types::Value::Text("delete".into())
        );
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
    fn a_library_of_the_first_version_takes_the_form_of_today_and_an_older_onda_leaves_it_alone() {
        let home = with_a_song();
        let known = Library::open(home.path()).unwrap().known().unwrap();
        assert_eq!(known[0].file, song("a.flac"));
        assert_eq!((known[0].presence, known[0].lost), (Presence::Here, false));
        assert_eq!(names(home.path()), ["library-version-1-1.db", "library.db"]);
        let whole = fs::read(database(home.path())).unwrap();
        for older in 1..STEPS.len() {
            match open_with(home.path(), &STEPS[..older]) {
                Err(Problem::Newer { found, known })
                    if (found, known) == (STEPS.len() as i64, older as i64) => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(fs::read(database(home.path())).unwrap(), whole);
    }

    #[test]
    fn files_that_lose_and_take_names_keep_their_rows() {
        let home = tempfile::tempdir().unwrap();
        let mut library = Library::open(home.path()).unwrap();
        for name in ["a.flac", "b.flac"] {
            library.keep_file(&song(name)).unwrap();
        }
        let mut known = library.known().unwrap();
        // b has the name of a, whose file is gone
        known[1].file.path = known[0].file.path.clone();
        (known[0].lost, known[0].presence) = (true, Presence::Gone);
        library.tidy(&known).unwrap();
        assert_eq!(library.known().unwrap(), known);
        // and the other way round
        known[0].file.path = PathBuf::from("/music/b.flac");
        (known[0].lost, known[0].presence) = (false, Presence::Here);
        library.tidy(&known).unwrap();
        known.reverse();
        assert_eq!(library.known().unwrap(), known);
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
                known: STEPS.len() as i64,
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

    /// A library of ten songs, and one of them under another name in the index of the names.
    fn with_a_damaged_index() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let mut library = Library::open(home.path()).unwrap();
        for n in 0..10 {
            library.keep_file(&song(&format!("{n}.flac"))).unwrap();
        }
        drop(library);
        let mut file = fs::read(database(home.path())).unwrap();
        // 10 is what a page of an index begins with
        let page = file
            .chunks_mut(4096)
            .find(|page| page[0] == 10 && page.windows(13).any(|name| name == b"/music/7.flac"));
        let page = page.expect("the index of the names");
        let at = page
            .windows(13)
            .position(|name| name == b"/music/7.flac")
            .unwrap();
        page[at + 9] = b'g';
        fs::write(database(home.path()), file).unwrap();
        home
    }

    #[test]
    fn a_damaged_index_is_made_again_and_the_library_stays() {
        let home = with_a_damaged_index();
        let before = fs::read(database(home.path())).unwrap();
        let mut library = Library::open(home.path()).unwrap();
        // what the index said is kept: it may have been the one that was right
        let copy = "library-before-repair-1.db";
        assert_eq!(names(home.path()), [copy, "library.db"]);
        let copy = fs::read(dir(home.path()).join(copy)).unwrap();
        // SQLite counts the copy as a change, in the header
        assert!(copy.len() == before.len() && copy[100..] == before[100..]);
        library.keep_file(&song("7.flac")).unwrap();
        assert_eq!(library.files().unwrap().len(), 10, "it is found by its name");
        library
            .db
            .execute("DELETE FROM files WHERE path = CAST('/music/7.flac' AS BLOB)", [])
            .unwrap();
        assert_eq!(library.files().unwrap().len(), 9);
    }

    #[test]
    fn a_library_with_the_same_file_twice_by_a_damaged_index_is_set_aside() {
        let home = with_a_damaged_index();
        let db = Connection::open(database(home.path())).unwrap();
        db.execute(
            "INSERT INTO files (path, size, modified, device, inode, added, state)
             VALUES (CAST('/music/7.flac' AS BLOB), 7, 0, 1, 2, 0, 'new')",
            [],
        )
        .expect("the index does not know that it is there");
        drop(db);
        let before = fs::read(database(home.path())).unwrap();
        assert!(matches!(Library::open(home.path()), Err(Problem::Damaged(_))));
        assert_eq!(names(home.path()), ["library-damaged-1.db"]);
        let aside = dir(home.path()).join("library-damaged-1.db");
        assert!(fs::read(aside).unwrap() == before, "it is not what was there");
        assert!(Library::open(home.path()).is_ok());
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
    fn a_library_that_is_sound_at_the_second_look_stays_where_it_is() {
        use rusqlite::ffi;
        for code in [ffi::SQLITE_CORRUPT, ffi::SQLITE_NOTADB] {
            let home = tempfile::tempdir().unwrap();
            drop(Library::open(home.path()).unwrap());
            let before = (names(home.path()), fs::read(database(home.path())).unwrap());
            let error = rusqlite::Error::SqliteFailure(ffi::Error::new(code), None);
            let told = Problem::Database(error).or_damaged(home.path());
            assert!(matches!(told, Problem::Database(_)), "{told:?}");
            let after = (names(home.path()), fs::read(database(home.path())).unwrap());
            assert_eq!(after, before, "nothing was moved, and nothing written");
            assert!(Library::open(home.path()).is_ok());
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
        let mut library = Library::open(&home).unwrap();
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

    /// What the tables have, as text.
    fn all_of(home: &Path) -> Vec<String> {
        let db = Connection::open(database(home)).unwrap();
        let mut all = Vec::new();
        for table in ["files", "folders", "tracks"] {
            let mut rows = db.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let columns = rows.column_count();
            let mut rows = rows.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                let values: Vec<_> = (0..columns).map(|at| row.get_ref(at).unwrap()).collect();
                all.push(format!("{table} {values:?}"));
            }
        }
        all
    }

    #[test]
    fn a_library_that_a_newer_onda_changed_after_it_was_opened_is_not_written_to() {
        type Write = fn(&mut Library) -> Result<(), Problem>;
        let writes: [(&str, Write); 6] = [
            ("turn", |library| {
                library.turn(None, Some((&song("b.flac"), None)), 1)
            }),
            ("take back", Library::take_back),
            ("count deaths", |library| library.count_deaths().map(drop)),
            ("keep folders", |library| {
                let folder = Folder {
                    path: "/music".into(),
                    inode: 3,
                    created: None,
                    parent: None,
                    apart: false,
                };
                library.keep_folders(&[(folder, None)]).map(drop)
            }),
            // a folder that the song is not in
            ("leave all but", |library| {
                library.leave_all_but(&["/other".into()])
            }),
            ("tidy", |library| {
                let mut known = library.known()?;
                known[0].presence = Presence::Away;
                library.tidy(&known)
            }),
        ];
        let mut wrong = Vec::new();
        for (name, write) in writes {
            for newer in [false, true] {
                let home = tempfile::tempdir().unwrap();
                let mut library = Library::open(home.path()).unwrap();
                library.turn(None, Some((&song("a.flac"), None)), 1).unwrap();
                let known = STEPS.len() as i64;
                if newer {
                    let other = Connection::open(database(home.path())).unwrap();
                    other.pragma_update(None, "user_version", known + 1).unwrap();
                }
                let before = all_of(home.path());
                let said = write(&mut library);
                let as_it_should = if newer {
                    matches!(&said, Err(Problem::Newer { found, known: last }) if (*found, *last) == (known + 1, known))
                        && all_of(home.path()) == before
                } else {
                    said.is_ok() && all_of(home.path()) != before
                };
                if !as_it_should {
                    wrong.push(format!(
                        "{name}, newer {newer}: {said:?}, {before:?} is {:?}",
                        all_of(home.path())
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn nobody_else_writes_between_the_look_at_the_version_and_the_end_of_a_change() {
        let home = tempfile::tempdir().unwrap();
        let mut library = Library::open(home.path()).unwrap();
        let other = Connection::open(database(home.path())).unwrap();
        other.busy_timeout(Duration::ZERO).unwrap();
        let write = || other.execute_batch("BEGIN IMMEDIATE; ROLLBACK;");
        write().unwrap();
        let change = library.change().unwrap();
        assert!(
            write().is_err(),
            "the change has the file for itself from its beginning"
        );
        drop(change);
        write().unwrap();
    }

    /// Every row of every table there was before the Fila was kept, as text.
    fn rows_before_the_fila(db: &Connection) -> Vec<String> {
        let mut rows = Vec::new();
        for table in ["files", "tracks", "folders"] {
            let mut all = db.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let columns = all.column_count();
            let mut found = all.query([]).unwrap();
            while let Some(row) = found.next().unwrap() {
                let values: Vec<rusqlite::types::Value> =
                    (0..columns).map(|at| row.get(at).unwrap()).collect();
                rows.push(format!("{table}: {values:?}"));
            }
        }
        rows
    }

    #[test]
    fn a_library_from_before_the_fila_was_kept_loses_no_row_when_it_takes_the_new_form() {
        let home = tempfile::tempdir().unwrap();
        let old = open_with(home.path(), &STEPS[..4]).unwrap();
        old.db
            .execute_batch(
                "INSERT INTO folders VALUES (1, CAST('/music' AS BLOB), 10, 5, NULL, 0),
                     (2, CAST('/music/disc' AS BLOB), 11, NULL, 1, 1);
                 INSERT INTO files (id, path, size, modified, device, inode, created, added, state, folder, lost) VALUES
                     (1, CAST('/music/a.flac' AS BLOB), 7, 8, 1, 2, 3, 4, 'read', 1, NULL),
                     (2, x'2F6D757369632FFF', 9, 8, 1, 3, NULL, 4, 'again', 2, x'2F78');
                 INSERT INTO tracks (file, place, sound, starts, ends, title, artist, album, album_artist, format, video)
                     VALUES (1, 0, CAST('/music/a.flac' AS BLOB), 0, 75, 'One', 'Ana', 'Disc', '', 'FLAC', 0),
                         (1, 1, CAST('/music/a.flac' AS BLOB), 75, NULL, 'Two', 'Ana', 'Disc', '', 'FLAC', 0);",
            )
            .unwrap();
        let before = rows_before_the_fila(&old.db);
        assert_eq!(before.len(), 6);
        drop(old);
        let new = Library::open(home.path()).unwrap();
        assert_eq!(rows_before_the_fila(&new.db), before);
        assert_eq!(
            new.fila().unwrap(),
            KeptFila::default(),
            "and there is no Fila yet"
        );
        let copy = Connection::open(dir(home.path()).join("library-version-4-1.db")).unwrap();
        assert_eq!(
            rows_before_the_fila(&copy),
            before,
            "a copy of the old form stays"
        );
    }

    fn a_fila() -> KeptFila {
        let known = |path: &Path| Track {
            of_library: true,
            title: "One".to_owned(),
            artist: "Ana".to_owned(),
            album: "Disc".to_owned(),
            duration: Some(3_000_000_000),
            format: "FLAC".to_owned(),
            ..Track::from_path(path)
        };
        KeptFila {
            tracks: vec![
                known(Path::new("/music/a.flac")),
                Track {
                    cue: Some(Span {
                        from: 75,
                        to: Some(150),
                    }),
                    ..known(Path::new("/music/disc.flac"))
                },
                Track {
                    cue: Some(Span { from: 150, to: None }),
                    ..known(Path::new("/music/disc.flac"))
                },
                Track::from_path(Path::new(OsStr::from_bytes(b"/music/\xff.mkv"))),
            ],
            order: vec![2, 0, 3, 1],
            current: Some(2),
            position: 1_234_567_890,
        }
    }

    #[test]
    fn the_fila_comes_back_as_it_was_kept() {
        let home = tempfile::tempdir().unwrap();
        let mut library = Library::open(home.path()).unwrap();
        library.keep_fila(&a_fila(), 1).unwrap();
        assert!(library.keep_place(Some(0), 77, 1).unwrap());
        drop(library);
        let mut library = Library::open(home.path()).unwrap();
        let there = KeptFila {
            current: Some(0),
            position: 77,
            ..a_fila()
        };
        assert_eq!(library.fila().unwrap(), there);
        library.keep_fila(&KeptFila::default(), 2).unwrap();
        assert_eq!(
            library.fila().unwrap(),
            KeptFila::default(),
            "and an empty one is empty"
        );
    }

    #[test]
    fn the_place_in_one_fila_is_not_kept_in_the_fila_of_another_onda() {
        let home = tempfile::tempdir().unwrap();
        let mut library = Library::open(home.path()).unwrap();
        library.keep_fila(&a_fila(), 1).unwrap();
        assert!(!library.keep_place(Some(0), 77, 2).unwrap());
        assert_eq!(library.fila().unwrap(), a_fila());
    }

    /// The writes that the test above goes through are all there are: whoever asks the open library's database for
    /// something, reads, or begins a change where the version is looked at.
    #[test]
    fn whoever_writes_to_the_open_library_begins_where_the_version_is_looked_at() {
        let source = include_str!("library.rs");
        let program = &source[..source.find("\nmod tests {").unwrap()];
        let program: String = program.split_whitespace().collect();
        let mut begun = 0;
        for after in program.split("self.db").skip(1) {
            if after
                .starts_with(".transaction_with_behavior(TransactionBehavior::Immediate)?;version(&change,")
            {
                begun += 1;
                continue;
            }
            let reads = [")", ".prepare_cached(\"SELECT"]
                .iter()
                .any(|read| after.starts_with(read));
            let what: String = after.chars().take(90).collect();
            assert!(
                reads,
                "does this write? then it begins with self.change(): {what}"
            );
        }
        assert_eq!(begun, 1, "one place where changes begin");
    }
}
