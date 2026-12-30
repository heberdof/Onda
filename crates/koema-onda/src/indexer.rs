//! The folders of the library read into its database, a little at a time, on a thread of its own: what files there
//! are, and the tags, the length and the format of each. The person's files are only read, and neither the window nor
//! the reading of what was opened into the Fila waits for any of this.
//!
//! A disk may stop answering in the middle of a look, and nothing can interrupt that: every look at the person's
//! folders is taken on a thread that is left behind when it takes too long, and the rest goes on.
//!
//! The same is done again when something changes in the folders while Onda is open: see [`crate::watch`].

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, channel},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use rusqlite::ErrorCode;

use crate::{
    cover, cue,
    failure::{self, Failure},
    library::{Done, File, Folder, Kept, Known, Library, Presence, Problem, Song, State, Unread, is_in},
    probe::{self, Info},
    scan::{self, Kind},
    track::Track,
    watch::{self, NoWatch, Pace, Watch},
};

/// How long the reading of a file may take: GStreamer is given 8 seconds, and 8 more to say what is wrong. Any other
/// look has half of it (a disk that was asleep needs some ten seconds to answer).
const PATIENCE: Duration = Duration::from_secs(30);

/// How long the songs are not given again, while files are read.
const BETWEEN: Duration = Duration::from_secs(1);

/// How many looks that got no answer end the search in a folder of the library, or the reading of the files of a
/// disk, until the next time: each leaves a thread behind.
const STALLS: usize = 3;

/// How long closing waits for the mark of the file being read to be taken back. One left there only makes the file
/// be passed over once.
const GOODBYE: Duration = Duration::from_millis(300);

/// How long a path that gave no answer is not asked again, with Onda open: each time leaves a thread behind.
const SILENCE: Duration = Duration::from_secs(600);

/// Why a folder of the library is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoFolder {
    Missing,
    /// It is the whole home folder of the person, or one that has it inside.
    WholeHome,
    Unreadable,
    DoesNotAnswer,
}

/// What one reading of the folders did.
#[derive(Debug, Default)]
pub struct Report {
    pub refused: Vec<(PathBuf, NoFolder)>,
    /// What could not be looked at, folders and files: whether something is there is not known.
    pub unseen: Vec<PathBuf>,
    /// How many files (and sheets) were opened and read.
    pub read: usize,
    /// The folders whose changes are not told while Onda is open, when they were to be.
    pub unwatched: Vec<(PathBuf, NoWatch)>,
    /// Why it ended before the end, if it did.
    pub problem: Option<Problem>,
}

/// Reads one file; what the tests put in the place of GStreamer.
type Reading = dyn Fn(&Path) -> Result<Info, Unread> + Send + Sync;

/// The reading of the folders, for as long as this lives. Letting go of it ends it at once.
pub struct Indexer {
    closed: Arc<AtomicBool>,
    report: Arc<Mutex<Option<Report>>>,
    kept: Arc<Mutex<Option<Vec<Kept>>>>,
    ended: Receiver<()>,
    /// Where it hears of the changes.
    context: glib::MainContext,
}

impl Drop for Indexer {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        self.context.wakeup();
        let _ = self.ended.recv_timeout(GOODBYE);
    }
}

impl Indexer {
    /// Reads `folders` into the library under `data_home`, from where the last time stopped. `home` is the home
    /// folder of the person, which is never read whole.
    pub fn start(data_home: &Path, home: &Path, folders: &[PathBuf]) -> Self {
        Self::with_reading(data_home, home, folders, PATIENCE, None, read_file)
    }

    /// The same, and then again each time something changes in the folders.
    pub fn stay(data_home: &Path, home: &Path, folders: &[PathBuf]) -> Self {
        let pace = Some(Pace::default());
        Self::with_reading(data_home, home, folders, PATIENCE, pace, read_file)
    }

    /// The same, when `folders` may not be all there are: the songs in none of them stay in the library.
    pub fn stay_with_all(data_home: &Path, home: &Path, folders: &[PathBuf]) -> Self {
        Self::begin(
            data_home,
            home,
            folders,
            false,
            PATIENCE,
            Some(Pace::default()),
            read_file,
        )
    }

    /// One of these, with `read` in the place of what reads a file, `patience` for how long it may take, and `pace`
    /// for when the changes are looked at, if they are.
    pub fn with_reading(
        data_home: &Path,
        home: &Path,
        folders: &[PathBuf],
        patience: Duration,
        pace: Option<Pace>,
        read: impl Fn(&Path) -> Result<Info, Unread> + Send + Sync + 'static,
    ) -> Self {
        Self::begin(data_home, home, folders, true, patience, pace, read)
    }

    fn begin(
        data_home: &Path,
        home: &Path,
        folders: &[PathBuf],
        those_are_all: bool,
        patience: Duration,
        pace: Option<Pace>,
        read: impl Fn(&Path) -> Result<Info, Unread> + Send + Sync + 'static,
    ) -> Self {
        let closed = Arc::new(AtomicBool::new(false));
        let report = Arc::new(Mutex::new(None));
        let kept = Arc::new(Mutex::new(None));
        let giving = kept.clone();
        let context = glib::MainContext::new();
        let (end, ended) = channel();
        let (shut, told, here) = (closed.clone(), report.clone(), context.clone());
        let (data_home, home, folders) = (data_home.to_owned(), home.to_owned(), folders.to_vec());
        std::thread::Builder::new()
            .name("onda-library".into())
            .spawn(move || {
                here.with_thread_default(|| {
                    let mut pass = Pass {
                        closed: shut,
                        kept: giving,
                        given: None,
                        home,
                        patience,
                        read: Arc::new(read),
                        report: Report::default(),
                        told,
                        pace,
                        watch: pace.map(|_| Watch::new(here.clone(), &folders)),
                        remote: HashMap::new(),
                        silent: HashMap::new(),
                        tried: HashMap::new(),
                        all: those_are_all.then(|| folders.clone()),
                    };
                    match pass.run(&data_home, &folders) {
                        Err(Stop::Problem(problem)) => {
                            pass.report.problem = Some(problem.or_damaged(&data_home));
                        }
                        Ok(()) | Err(Stop::Closed) => {}
                    }
                    pass.tell();
                })
                .expect("nobody else has the context");
                let _ = end.send(());
            })
            .expect("the library's thread starts");
        Self {
            closed,
            report,
            kept,
            ended,
            context,
        }
    }

    /// What the last reading did, once it is over.
    pub fn report(&self) -> Option<Report> {
        self.report.lock().expect("never held across a panic").take()
    }

    /// What is in the library, once each time it may have changed: first as the last time left it.
    pub fn kept(&self) -> Option<Vec<Kept>> {
        self.kept.lock().expect("never held across a panic").take()
    }
}

/// Why everything stops.
enum Stop {
    Closed,
    Problem(Problem),
}

/// Why a look has no answer.
enum Halt {
    /// It took too long, and is left behind.
    Stuck,
    /// It broke.
    Broke,
}

struct Pass {
    closed: Arc<AtomicBool>,
    kept: Arc<Mutex<Option<Vec<Kept>>>>,
    /// When the songs were last given.
    given: Option<Instant>,
    home: PathBuf,
    patience: Duration,
    read: Arc<Reading>,
    report: Report,
    told: Arc<Mutex<Option<Report>>>,
    /// With these it goes on after the first reading.
    pace: Option<Pace>,
    watch: Option<Watch>,
    /// Whether a disk is of another computer.
    remote: HashMap<u64, bool>,
    /// When a path gave no answer.
    silent: HashMap<PathBuf, Instant>,
    /// The size and the date of the files that could not be read since Onda opened: they are not read again because
    /// another changed.
    tried: HashMap<PathBuf, (i64, i64)>,
    /// The folders of the library, where it is known that there is no other: what is in none of them is not of it.
    all: Option<Vec<PathBuf>>,
}

#[cfg(test)]
thread_local! {
    /// The next folder is listed with nothing in it and this error.
    static LISTS_BADLY: std::cell::Cell<Option<io::Error>> = const { std::cell::Cell::new(None) };
    /// What a test does once a folder was listed.
    static AFTER_THE_LIST: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
}

/// What was found in the folders.
#[derive(Default)]
struct Found {
    files: Vec<File>,
    /// The folders seen, and those that are never read: the home folder and those it is in.
    folders: HashSet<(u64, u64)>,
    /// The folders whose entries were read, by the path they were reached by.
    listed: HashMap<PathBuf, Listed>,
    /// The disks of those folders, and whether each keeps the numbers of its files.
    keeping: HashMap<i64, bool>,
}

/// A folder whose entries were read.
struct Listed {
    any: bool,
    /// The folder itself, but for one that was read by another path.
    itself: Option<File>,
}

/// How many files of each disk got no answer.
type Stuck = HashMap<i64, usize>;

fn has_stopped(stuck: &Stuck, file: &File) -> bool {
    stuck.get(&file.device).is_some_and(|&times| times >= STALLS)
}

impl Pass {
    fn run(&mut self, data_home: &Path, folders: &[PathBuf]) -> Result<(), Stop> {
        let mut library = self.keep(|| Library::open(data_home))?;
        // what a file did to Onda the last time is counted before anything is read
        let deadly = self.keep(|| library.count_deaths())?;
        // before the songs are shown: the folders may take long to be looked at
        if let Some(all) = &self.all {
            self.keep(|| library.leave_all_but(all))?;
        }
        self.give(&library)?;
        loop {
            if let Some(watch) = &mut self.watch {
                for path in watch.begin() {
                    self.tried.remove(&path);
                    self.silent.remove(&path);
                }
            }
            self.look(&mut library, &deadly, folders)?;
            self.give(&library)?;
            if self.pace.is_none() {
                return Ok(());
            }
            self.tell();
            self.wait()?;
        }
    }

    /// Compares the library with the folders and reads what changed.
    fn look(
        &mut self,
        library: &mut Library,
        deadly: &HashSet<PathBuf>,
        folders: &[PathBuf],
    ) -> Result<(), Stop> {
        let mut found = Found::default();
        for folder in folders {
            self.enter(folder, &mut found)?;
        }
        self.settle_the_watch(folders)?;
        let mut stuck = Stuck::new();
        let sheets = self.open_sheets(&mut found, &mut stuck)?;
        let queue = self.choose(library, &found, &sheets, deadly)?;
        self.read_all(library, &queue, &sheets, &mut stuck)
    }

    /// Tells what is in the library now.
    fn give(&mut self, library: &Library) -> Result<(), Stop> {
        let kept = self.keep(|| library.kept().map_err(Problem::from))?;
        *self.kept.lock().expect("never held across a panic") = Some(kept);
        self.given = Some(Instant::now());
        Ok(())
    }

    fn tell(&mut self) {
        let report = std::mem::take(&mut self.report);
        *self.told.lock().expect("never held across a panic") = Some(report);
    }

    /// Waits until it is time to look at the folders again.
    fn wait(&mut self) -> Result<(), Stop> {
        loop {
            if self.is_closed() {
                return Err(Stop::Closed);
            }
            let (Some(watch), Some(pace)) = (&mut self.watch, self.pace) else {
                return Ok(());
            };
            if watch.disks_changed() {
                self.silent.clear();
                self.remote.clear();
            }
            let new = watch.new_ones();
            if new.is_empty() && watch.wait(pace) {
                return Ok(());
            }
            for path in new {
                self.watch_new(path)?;
            }
        }
    }

    /// Watches a folder that came, and those in it: what is still being copied into them is waited for.
    fn watch_new(&mut self, path: PathBuf) -> Result<(), Stop> {
        let mut left = vec![path];
        while let Some(folder) = left.pop() {
            let at = folder.clone();
            match self.ask(&folder, move || fs::symlink_metadata(at))? {
                Ok(Ok(meta)) if meta.is_dir() => self.watch_folder(&folder, &meta)?,
                _ => continue,
            }
            let at = folder.clone();
            let inside = self.ask(&folder, move || {
                let within = fs::read_dir(at)?.flatten();
                let folders = within.filter(|entry| {
                    !entry.file_name().as_encoded_bytes().starts_with(b".")
                        && entry.file_type().is_ok_and(|kind| kind.is_dir())
                });
                Ok::<_, io::Error>(folders.map(|entry| entry.path()).collect::<Vec<_>>())
            })?;
            if let Ok(Ok(inside)) = inside {
                left.extend(inside);
            }
        }
        Ok(())
    }

    /// Watches a folder of the library, before what is in it is listed. One on another computer is not: it tells
    /// nothing of what others do there.
    fn watch_folder(&mut self, folder: &Path, meta: &fs::Metadata) -> Result<(), Stop> {
        if self.watch.is_none() {
            return Ok(());
        }
        let remote = match self.remote.get(&meta.dev()) {
            Some(remote) => *remote,
            None => {
                let at = folder.to_owned();
                let Ok(remote) = self.ask(folder, move || watch::is_remote(&at))? else {
                    self.report.unwatched.push((folder.to_owned(), NoWatch::Silent));
                    return Ok(());
                };
                self.remote.insert(meta.dev(), remote);
                remote
            }
        };
        if remote {
            self.report.unwatched.push((folder.to_owned(), NoWatch::Network));
        } else if let Some(watch) = &mut self.watch {
            watch.add(folder, (meta.dev(), meta.ino()));
        }
        Ok(())
    }

    /// Once the folders were seen: ends the watches that are of no use, and watches for those that may come.
    fn settle_the_watch(&mut self, folders: &[PathBuf]) -> Result<(), Stop> {
        if self.watch.is_none() {
            return Ok(());
        }
        let mut above = HashSet::new();
        for folder in folders.iter().filter(|folder| folder.is_absolute()) {
            let at = folder.clone();
            let nearest = self.ask(folder, move || {
                at.ancestors()
                    .skip(1)
                    .find(|above| above.is_dir())
                    .filter(|above| !watch::is_remote(above))
                    .map(Path::to_owned)
            })?;
            above.extend(nearest.ok().flatten());
        }
        if let Some(watch) = &mut self.watch {
            let refused = watch.settle(&above).into_iter();
            self.report.unwatched.extend(refused);
        }
        Ok(())
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Does `work`, which writes to the library, again and again while another program holds it: what was read is
    /// not lost for that.
    fn keep<T>(&self, mut work: impl FnMut() -> Result<T, Problem>) -> Result<T, Stop> {
        loop {
            match work() {
                Ok(done) => return Ok(done),
                Err(Problem::Database(error))
                    if matches!(
                        error.sqlite_error_code(),
                        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
                    ) =>
                {
                    if self.is_closed() {
                        return Err(Stop::Closed);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(problem) => return Err(Stop::Problem(problem)),
            }
        }
    }

    /// Does `look`, which touches the person's disk, on a thread of its own, and leaves it there when there is no
    /// answer in time.
    fn aside<T: Send + 'static>(
        &self,
        patience: Duration,
        look: impl FnOnce() -> T + Send + 'static,
    ) -> Result<Result<T, Halt>, Stop> {
        let (tell, told) = channel();
        let begun = Instant::now();
        let thread = std::thread::Builder::new()
            .name("onda-library-disk".into())
            .spawn(move || {
                let _ = tell.send(look());
            });
        if thread.is_err() {
            return Ok(Err(Halt::Broke));
        }
        loop {
            match told.recv_timeout(Duration::from_millis(50)) {
                Ok(answer) => return Ok(Ok(answer)),
                Err(RecvTimeoutError::Disconnected) => return Ok(Err(Halt::Broke)),
                Err(RecvTimeoutError::Timeout) if self.is_closed() => return Err(Stop::Closed),
                Err(RecvTimeoutError::Timeout) if begun.elapsed() > patience => return Ok(Err(Halt::Stuck)),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// A look at `path` as [`Pass::aside`], but for one that gave no answer a while ago.
    fn ask<T: Send + 'static>(
        &mut self,
        path: &Path,
        look: impl FnOnce() -> T + Send + 'static,
    ) -> Result<Result<T, Halt>, Stop> {
        let since = self.silent.get(path);
        if since.is_some_and(|since| since.elapsed() < SILENCE) {
            return Ok(Err(Halt::Stuck));
        }
        let answer = self.aside(self.patience / 2, look)?;
        if matches!(answer, Err(Halt::Stuck)) {
            self.silent.insert(path.to_owned(), Instant::now());
        }
        Ok(answer)
    }

    /// Finds the files of a folder of the library.
    fn enter(&mut self, folder: &Path, found: &mut Found) -> Result<(), Stop> {
        if !folder.is_absolute() {
            // written wrong in the list: it would be looked for in the folder Onda was started in
            self.report.refused.push((folder.to_owned(), NoFolder::Missing));
            return Ok(());
        }
        let (at, home) = (folder.to_owned(), self.home.clone());
        let looked = self.ask(folder, move || {
            let above: HashSet<_> = home
                .canonicalize()?
                .ancestors()
                .filter_map(|folder| fs::metadata(folder).ok())
                .map(|meta| (meta.dev(), meta.ino()))
                .collect();
            Ok::<_, io::Error>((fs::metadata(at)?, above))
        })?;
        let why = match looked {
            Ok(Ok((meta, above))) => {
                let same = (meta.dev(), meta.ino());
                if above.contains(&same) {
                    NoFolder::WholeHome
                } else if !meta.is_dir() {
                    NoFolder::Missing
                } else {
                    found.folders.extend(above);
                    if found.folders.insert(same) {
                        let mut stalls = 0;
                        if self.walk(folder, &meta, found, &mut stalls)? {
                            self.report.unseen.push(folder.to_owned());
                        }
                    }
                    // one read by another path tells nothing of the files known by this one
                    let other = Listed {
                        any: false,
                        itself: None,
                    };
                    found.listed.entry(folder.to_owned()).or_insert(other);
                    return Ok(());
                }
            }
            Ok(Err(error)) if error.kind() == io::ErrorKind::NotFound => NoFolder::Missing,
            Ok(Err(_)) | Err(Halt::Broke) => NoFolder::Unreadable,
            Err(Halt::Stuck) => NoFolder::DoesNotAnswer,
        };
        self.report.refused.push((folder.to_owned(), why));
        Ok(())
    }

    /// Looks at what is in a folder. Tells if it is not there any more.
    fn walk(
        &mut self,
        folder: &Path,
        meta: &fs::Metadata,
        found: &mut Found,
        stalls: &mut usize,
    ) -> Result<bool, Stop> {
        self.watch_folder(folder, meta)?;
        let at = folder.to_owned();
        let seen = (meta.dev(), meta.ino());
        let list = move || -> io::Result<_> {
            let entries = scan::if_there(&at, scan::list(&at))?;
            // a disk that went meanwhile leaves its place, which is another folder
            let same = |now: fs::Metadata| (now.dev(), now.ino()) == seen;
            match entries {
                Some(_) if !fs::metadata(&at).is_ok_and(same) => Err(io::ErrorKind::NotFound.into()),
                entries => Ok(entries),
            }
        };
        let answer = self.ask(folder, list)?;
        #[cfg(test)]
        let answer = LISTS_BADLY
            .take()
            .map_or(answer, |error| Ok(Ok(Some((Vec::new(), Some(error))))));
        let entries = match answer {
            Ok(Ok(Some((entries, None)))) => entries,
            Ok(Ok(None)) => return Ok(true),
            Ok(Ok(Some((entries, Some(_))))) => {
                self.report.unseen.push(folder.to_owned());
                entries
            }
            other => {
                *stalls += usize::from(matches!(other, Err(Halt::Stuck)));
                self.report.unseen.push(folder.to_owned());
                return Ok(false);
            }
        };
        let listed = Listed {
            any: !entries.is_empty(),
            itself: Some(File::of(folder, meta)),
        };
        found.listed.insert(folder.to_owned(), listed);
        if let Entry::Vacant(new) = found.keeping.entry(meta.dev() as i64) {
            let at = folder.to_owned();
            // no answer is not a yes
            let keeps = self.ask(folder, move || !cfg!(test) && watch::keeps_numbers(&at))?;
            new.insert(matches!(keeps, Ok(true)));
        }
        #[cfg(test)]
        if let Some(goes) = AFTER_THE_LIST.take() {
            goes(folder);
        }
        if !self.take(folder, entries, found, stalls)? {
            return Ok(false);
        }
        // the disk may have gone, with all that was seen on it: only in the same folder is what went known to be deleted
        let at = folder.to_owned();
        let now = self.ask(folder, move || scan::if_there(&at, fs::metadata(&at)))?;
        match now {
            Ok(Ok(Some(now))) if (now.dev(), now.ino()) == seen => Ok(false),
            Ok(Ok(None)) => {
                found.listed.remove(folder);
                Ok(true)
            }
            _ => {
                self.report.unseen.push(folder.to_owned());
                Ok(false)
            }
        }
    }

    /// Looks at the entries of a folder. Tells if any of them is not there any more.
    fn take(
        &mut self,
        folder: &Path,
        entries: Vec<PathBuf>,
        found: &mut Found,
        stalls: &mut usize,
    ) -> Result<bool, Stop> {
        let mut gone = false;
        for entry in entries {
            if *stalls >= STALLS {
                // all that was not looked at yet, here and in the folders above
                self.report.unseen.push(folder.to_owned());
                return Ok(gone);
            }
            let at = entry.clone();
            match self.ask(&entry, move || scan::if_there(&at, scan::kind(&at)))? {
                Ok(Ok(None)) => gone = true,
                Ok(Ok(Some((Kind::Folder, meta)))) => {
                    if found.folders.insert((meta.dev(), meta.ino())) {
                        gone |= self.walk(&entry, &meta, found, stalls)?;
                    }
                }
                // a pipe with the name of a song would wait for whoever writes to it
                Ok(Ok(Some((Kind::File, meta)))) if meta.is_file() => {
                    found.files.push(File::of(&entry, &meta))
                }
                Ok(Ok(Some(_))) => {}
                other => {
                    *stalls += usize::from(matches!(other, Err(Halt::Stuck)));
                    self.report.unseen.push(entry);
                }
            }
        }
        Ok(gone)
    }

    /// Opens the sheets among the files found: each time, for what they describe is not told by the database. The
    /// sound files of a sheet that opens leave the list, and a sheet counts as changed when one of them does.
    fn open_sheets(&mut self, found: &mut Found, stuck: &mut Stuck) -> Result<HashMap<PathBuf, Sheet>, Stop> {
        let mut sheets = HashMap::new();
        for file in found.files.iter_mut().filter(|file| scan::is_cue(&file.path)) {
            if has_stopped(stuck, file) {
                // the reading skips the whole disk too
                continue;
            }
            let at = file.path.clone();
            let opened = self.ask(&file.path, move || {
                let opened = cue::open(&at)?;
                let sounds: Vec<_> = opened.files.iter().map(fs::metadata).collect();
                Ok((opened, sounds))
            })?;
            if matches!(opened, Err(Halt::Stuck)) {
                *stuck.entry(file.device).or_default() += 1;
            }
            let sheet = match opened {
                Ok(Ok((opened, sounds))) => {
                    for sound in sounds.into_iter().flatten() {
                        let sound = File::of(&file.path, &sound);
                        file.size = file.size.saturating_add(sound.size);
                        file.modified = file.modified.max(sound.modified);
                    }
                    Ok(opened)
                }
                // what it needs may come later, with nothing changing in the sheet
                Ok(Err(cue::Problem::MissingFile(_) | cue::Problem::Unreadable(_))) | Err(_) => {
                    Err(Unread::again("sheet"))
                }
                Ok(Err(_)) => Err(Unread::bad("sheet")),
            };
            sheets.insert(file.path.clone(), sheet);
        }
        let described: HashSet<&PathBuf> = sheets
            .values()
            .flatten()
            .flat_map(|opened| &opened.files)
            .collect();
        found.files.retain(|file| !described.contains(&file.path));
        Ok(sheets)
    }

    /// The files to read now, in the order they were found.
    fn choose(
        &self,
        library: &mut Library,
        found: &Found,
        sheets: &HashMap<PathBuf, Sheet>,
        deadly: &HashSet<PathBuf>,
    ) -> Result<Vec<(File, Option<i64>)>, Stop> {
        let rows = self.keep_folders(library, found)?;
        let before = self.keep(|| library.known().map_err(Problem::from))?;
        let folders = self.keep(|| library.folders().map_err(Problem::from))?;
        let now = self.follow(&before, &folders, &rows, found, sheets);
        let changed: Vec<Known> = before
            .iter()
            .zip(&now)
            .filter(|(before, now)| before != now)
            .map(|(_, now)| now.clone())
            .collect();
        if !changed.is_empty() {
            self.keep(|| library.tidy(&changed))?;
        }
        let known: HashMap<&Path, &Known> = now
            .iter()
            .filter(|known| !known.lost)
            .map(|known| (known.file.path.as_path(), known))
            .collect();
        let mut taken: HashMap<_, &Path> = found
            .files
            .iter()
            .filter(|file| known.contains_key(file.path.as_path()))
            .map(|file| (file.identity(), file.path.as_path()))
            .collect();
        let (begun, mut later) = (now_in_nanos(), false);
        let mut queue: Vec<File> = found
            .files
            .iter()
            .filter(|file| {
                let known = known.get(file.path.as_path());
                // the same file by another name is not another song
                if *taken.entry(file.identity()).or_insert(&file.path) != file.path && known.is_none() {
                    return false;
                }
                !deadly.contains(&file.path)
                    && known.is_none_or(|known| {
                        !known.file.is_as_it_was(file) || matches!(known.state, State::Again | State::Reading)
                    })
                    && self.tried.get(&file.path) != Some(&(file.size, file.modified))
            })
            .filter(|file| {
                // with Onda open, one that may still be being copied is read the next time
                let fresh = self.pace.is_some_and(|pace| {
                    let age = begun.saturating_sub(file.modified);
                    (0..pace.quiet.as_nanos() as i64).contains(&age)
                });
                later |= fresh;
                !fresh
            })
            .cloned()
            .collect();
        // one that takes all the patience there is each time does not keep the others from their turn
        queue.sort_by_key(|file| {
            known
                .get(file.path.as_path())
                .is_some_and(|known| known.state == State::Again)
        });
        if let Some(watch) = &self.watch
            && later
        {
            watch.look_again();
        }
        let row_of = |file: &File| rows.get(file.path.parent()?).copied();
        let with_folder = |file: File| {
            let row = row_of(&file);
            (file, row)
        };
        Ok(queue.into_iter().map(with_folder).collect())
    }

    /// Keeps the folders that the files are in, and those these are in: they tell later what it means that a file is
    /// not found. Gives the row of each.
    fn keep_folders(&self, library: &mut Library, found: &Found) -> Result<HashMap<PathBuf, i64>, Stop> {
        let mut paths: Vec<&Path> = Vec::new();
        let mut places = HashMap::new();
        for file in &found.files {
            let new = file.path.ancestors().skip(1).take_while(|at| {
                found
                    .listed
                    .get(*at)
                    .is_some_and(|listed| listed.itself.is_some())
                    && !places.contains_key(*at)
            });
            let new: Vec<&Path> = new.collect();
            for at in new.into_iter().rev() {
                places.insert(at, paths.len());
                paths.push(at);
            }
        }
        let itself = |at: &Path| found.listed.get(at)?.itself.as_ref();
        let folders: Vec<(Folder, Option<usize>)> = paths
            .iter()
            .filter_map(|at| {
                let (folder, above) = (itself(at)?, at.parent());
                let kept = Folder {
                    path: folder.path.clone(),
                    inode: folder.inode,
                    created: folder.created,
                    parent: None,
                    apart: above
                        .and_then(itself)
                        .is_some_and(|above| above.device != folder.device),
                };
                Some((kept, above.and_then(|above| places.get(above)).copied()))
            })
            .collect();
        let rows = self.keep(|| library.keep_folders(&folders))?;
        Ok(paths.into_iter().map(Path::to_owned).zip(rows).collect())
    }

    /// Where the files known are now, in the same order: the same place, another one, out of reach or gone.
    fn follow(
        &self,
        known: &[Known],
        folders: &HashMap<i64, Folder>,
        rows: &HashMap<PathBuf, i64>,
        found: &Found,
        sheets: &HashMap<PathBuf, Sheet>,
    ) -> Vec<Known> {
        let at: HashMap<&Path, &File> = found
            .files
            .iter()
            .map(|file| (file.path.as_path(), file))
            .collect();
        let sounds: HashSet<&PathBuf> = sheets
            .values()
            .flatten()
            .flat_map(|opened| &opened.files)
            .collect();
        let disks = disks(known, &found.files, &at);
        let out_of_reach: HashSet<&Path> = self
            .report
            .unseen
            .iter()
            .chain(self.report.refused.iter().map(|(folder, _)| folder))
            .map(PathBuf::as_path)
            .collect();
        // whether the file is known to be deleted: the nearest folder it was in, of those that are there, is the same one
        // it was, and was read whole, also when nothing is left in it. Nothing, if that is not proved
        let proved = |known: &Known| {
            let mut folder = folders.get(&known.folder?)?;
            loop {
                if out_of_reach.contains(folder.path.as_path()) {
                    return None;
                }
                if let Some(listed) = found.listed.get(&folder.path) {
                    let itself = listed.itself.as_ref()?;
                    return is_same(folder, itself).then_some(Presence::Gone);
                }
                if folder.apart {
                    // the disk that was there may be what is missing
                    return None;
                }
                folder = folders.get(&folder.parent?)?;
            }
        };
        // where there is no such proof: the nearest folder that could be looked at has something in it, and its disk is
        // the one the file was on. Nothing, if the file is in none of the folders of the library
        let why_not_found = |file: &File| {
            file.path.ancestors().find_map(|at| {
                if out_of_reach.contains(at) {
                    return Some(Presence::Away);
                }
                let listed = found.listed.get(at)?;
                Some(match &listed.itself {
                    // the folder where another disk goes may have something in it when that disk is not there
                    Some(folder) if listed.any && disks.contains(&(file.device, folder.device)) => {
                        Presence::Gone
                    }
                    _ => Presence::Away,
                })
            })
        };
        let to = moves(
            known,
            &own_disks(known, folders, found),
            &found.files,
            &at,
            &linked(found),
        );
        let given: HashSet<&Path> = to.iter().flatten().map(|file| file.path.as_path()).collect();
        let mut now = known.to_vec();
        for (known, to) in now.iter_mut().zip(to) {
            if let Some(file) = to {
                // a song with no title has the name of its file, and those of a sheet name the sound files
                let renamed = file.path.file_stem() != known.file.path.file_stem();
                if known.state == State::Read && (renamed || scan::is_cue(&file.path)) {
                    known.state = State::Again;
                }
                known.file.path.clone_from(&file.path);
                known.lost = false;
            } else if given.contains(known.file.path.as_path()) {
                // the file that has its name is another one that was known: its own is not there
                known.lost = true;
            }
            let path = &known.file.path;
            let there = at.get(path.as_path()).filter(|_| !known.lost);
            known.presence = match (there, sheets.get(path)) {
                // the reading before this one may still have written of a folder taken out
                _ if self.all.as_ref().is_some_and(|all| !is_in(path, all)) => Presence::Gone,
                // its songs come by the sheet
                _ if sounds.contains(path) => Presence::Gone,
                // one that is gone does not come back because its folder is out of reach
                (None, _) if known.presence == Presence::Gone => Presence::Gone,
                (None, _) if out_of_reach.contains(path.as_path()) => Presence::Away,
                // it may be of a disk that had the number of another, and nothing else tells which of them this is
                (None, _) if known.presence == Presence::Away => proved(known).unwrap_or(Presence::Away),
                (None, _) => proved(known)
                    .or_else(|| why_not_found(&known.file))
                    .unwrap_or(known.presence),
                // the songs of a sheet are in other files
                (Some(_), Some(Err(unread))) if unread.again => Presence::Away,
                (Some(_), None) if scan::is_cue(path) => Presence::Away,
                (Some(_), _) => Presence::Here,
            };
            // the size and the date of one that changed are kept when it is read. The number of a disk may be another
            // each time the computer starts
            if there.is_some() {
                let row = path.parent().and_then(|folder| rows.get(folder));
                known.folder = row.copied().or(known.folder);
            }
            if let Some(file) = there
                && (to.is_some() || known.file.is_as_it_was(file))
            {
                (known.file.device, known.file.inode, known.file.created) = file.identity();
            }
        }
        now
    }

    /// Reads the files one at a time. What one turned out to be and the mark of the next go in one write.
    fn read_all(
        &mut self,
        library: &mut Library,
        queue: &[(File, Option<i64>)],
        sheets: &HashMap<PathBuf, Sheet>,
        stuck: &mut Stuck,
    ) -> Result<(), Stop> {
        let mut done: Option<Done> = None;
        for (file, folder) in queue {
            if self.is_closed() {
                break;
            }
            if has_stopped(stuck, file) {
                continue;
            }
            self.keep(|| library.turn(done.as_ref(), Some((file, *folder)), now_in_nanos()))?;
            if self.given.is_none_or(|given| given.elapsed() >= BETWEEN) {
                self.give(library)?;
            }
            self.report.read += 1;
            let read = match self.look_into(file, sheets.get(&file.path)) {
                Ok(read) => read,
                Err(stop) => {
                    // closed by the person: the file did nothing wrong
                    let _ = library.take_back();
                    return Err(stop);
                }
            };
            let songs = read.unwrap_or_else(|halt| {
                if matches!(halt, Halt::Stuck) {
                    *stuck.entry(file.device).or_default() += 1;
                }
                Err(Unread::again("no-answer"))
            });
            // a sheet that does not open waits for another file
            let waits = matches!(sheets.get(&file.path), Some(Err(_)));
            if !waits && songs.as_ref().is_err_and(|unread| unread.again) {
                self.tried.insert(file.path.clone(), (file.size, file.modified));
            }
            done = Some(Done {
                path: file.path.clone(),
                songs,
            });
        }
        self.keep(|| library.turn(done.as_ref(), None, now_in_nanos()))
    }

    /// The songs of a file, or of a sheet. What changed while it was read does not count.
    fn look_into(
        &self,
        file: &File,
        sheet: Option<&Sheet>,
    ) -> Result<Result<Result<Vec<Song>, Unread>, Halt>, Stop> {
        let sheet = match sheet {
            None => None,
            Some(Ok(opened)) => Some(opened),
            Some(Err(unread)) => return Ok(Ok(Err(unread.clone()))),
        };
        let mut paths = vec![file.path.clone()];
        if let Some(opened) = sheet {
            paths.clone_from(&opened.files);
            paths.dedup();
        }
        let mut infos = HashMap::new();
        for path in paths {
            let (at, read) = (path.clone(), self.read.clone());
            let read = self.aside(self.patience, move || {
                let before = fs::metadata(&at).map(|meta| File::of(&at, &meta));
                let info = read(&at);
                let after = fs::metadata(&at).map(|meta| File::of(&at, &meta));
                match (before, after) {
                    (Ok(before), Ok(after)) if before.is_as_it_was(&after) => info,
                    (Ok(_), Ok(_)) => Err(Unread::again("changed")),
                    _ => Err(Unread::again("unreadable")),
                }
            })?;
            match read {
                Ok(Ok(mut info)) => {
                    // the last song of a sheet is not cut for a guess
                    if sheet.is_some() && info.guessed {
                        info.duration = None;
                    }
                    infos.insert(path, info)
                }
                Ok(Err(unread)) => return Ok(Ok(Err(unread))),
                Err(halt) => return Ok(Err(halt)),
            };
        }
        let song = |mut track: Track| {
            let info = &infos[&track.path];
            probe::settle(&mut track, info);
            Song::of(track, info)
        };
        Ok(Ok(Ok(match sheet {
            None => vec![song(Track::from_path(&file.path))],
            Some(opened) => opened
                .tracks
                .iter()
                .zip(&opened.songs)
                .map(|(track, named)| Song {
                    // the window names a song the sheet does not
                    title: named.title.clone(),
                    number: Some(named.number),
                    ..song(track.clone())
                })
                .collect(),
        })))
    }
}

/// What tells a file from another one that got its number, where the disk keeps the date it was made.
fn made(file: &File) -> Option<(i64, i64)> {
    file.created.map(|created| (file.inode, created))
}

/// The disks that are there, by the number they had and the one they have. A number is of the place where a disk is
/// connected, and another one may have it now: only a file that was there, and is still found, tells.
fn disks(known: &[Known], files: &[File], at: &HashMap<&Path, &File>) -> HashSet<(i64, i64)> {
    let by_made: HashMap<_, &File> = files
        .iter()
        .filter_map(|file| Some((made(file)?, file)))
        .collect();
    known
        .iter()
        .filter(|known| known.presence == Presence::Here)
        .filter_map(|Known { file: before, .. }| {
            let same = made(before).and_then(|made| by_made.get(&made).copied());
            // some disks give their files other numbers each time they are connected
            let file = same.or_else(|| {
                at.get(before.path.as_path())
                    .copied()
                    .filter(|file| file.created == before.created && file.is_as_it_was(before))
            })?;
            Some((before.device, file.device))
        })
        .collect()
}

/// The number that the disk of each of those known has now, where it is one that keeps the numbers of its files and is
/// proved to be there: a folder the song was in, on that disk, is the same one. On btrfs each subvolume is such a disk,
/// and two of them may have files of one number made at one instant (a snapshot has all of them).
fn own_disks(known: &[Known], folders: &HashMap<i64, Folder>, found: &Found) -> Vec<Option<i64>> {
    let own = |known: &Known| {
        let mut folder = folders.get(&known.folder?)?;
        loop {
            let itself = found
                .listed
                .get(&folder.path)
                .and_then(|listed| listed.itself.as_ref());
            if let Some(itself) = itself.filter(|itself| is_same(folder, itself)) {
                return found.keeping.get(&itself.device)?.then_some(itself.device);
            }
            if folder.apart {
                return None;
            }
            folder = folders.get(&folder.parent?)?;
        }
    };
    known.iter().map(own).collect()
}

/// Whether the folder that was read is the one that was known at its path.
fn is_same(before: &Folder, itself: &File) -> bool {
    // a disk that keeps no date for its root may give zero: that is every such disk
    (itself.inode, itself.created) == (before.inode, before.created) && before.created > Some(0)
}

/// The files that are on another disk than the folder they are in: links to them are there.
fn linked(found: &Found) -> HashMap<(i64, i64, Option<i64>), &File> {
    let folder_of = |file: &File| found.listed.get(file.path.parent()?)?.itself.as_ref();
    let apart = |file: &&File| folder_of(file).is_some_and(|folder| folder.device != file.device);
    let files = found.files.iter().filter(apart);
    files.map(|file| (file.identity(), file)).collect()
}

/// The file that each of those known is now, when it has another path. On its own disk (see [`own_disks`]) it is the one
/// with its number, made when it was made, whatever changed in it. Of another disk it is only one that is `linked`,
/// and that has the size and the date too. Where its own disk is not known, or does not keep the numbers, the size and
/// the date have to be the same too. In doubt it is another file, and what is known by its path stays with the path.
///
/// One whose name was taken is also the same when that name is of nobody known and the size and the date are its own.
fn moves<'a>(
    known: &[Known],
    own: &[Option<i64>],
    files: &'a [File],
    at: &HashMap<&Path, &'a File>,
    linked: &HashMap<(i64, i64, Option<i64>), &'a File>,
) -> Vec<Option<&'a File>> {
    let mut same_disk: HashMap<_, &File> = HashMap::new();
    let mut other_disk: HashMap<_, Vec<&File>> = HashMap::new();
    for file in files {
        same_disk.entry(file.identity()).or_insert(file);
        if let Some(made) = made(file) {
            other_disk.entry(made).or_default().push(file);
        }
    }
    let stays = |known: &Known| {
        let (before, there) = (&known.file, at.get(known.file.path.as_path()));
        !known.lost
            && there.is_some_and(|file| {
                file.identity() == before.identity()
                    || made(file).is_some() && made(file) == made(before)
                    // some disks give their files other numbers each time they are connected, and one date to many
                    || file.created == before.created && file.is_as_it_was(before)
            })
    };
    // one file may have two names, and be known by both
    let mut claimed: HashSet<&Path> = known
        .iter()
        .filter(|known| stays(known))
        .map(|known| known.file.path.as_path())
        .collect();
    let mut to: Vec<Option<&File>> = known
        .iter()
        .zip(own)
        .map(|(known, own)| {
            let before = &known.file;
            if stays(known) {
                return None;
            }
            let same = |device| same_disk.get(&(device, before.inode, before.created)).copied();
            let as_it_was = |file: &&File| file.is_as_it_was(before);
            let other = || match other_disk.get(&made(before)?)?.as_slice() {
                [file] if file.is_as_it_was(before) => Some(*file),
                _ => None,
            };
            let file = match own {
                // an old disk may give one date, zero, to many
                Some(device) => same(*device)
                    .filter(|file| before.created > Some(0) || as_it_was(file))
                    .or_else(|| linked.get(&before.identity()).copied().filter(as_it_was)),
                None => same(before.device).filter(as_it_was).or_else(other),
            }?;
            claimed.insert(file.path.as_path()).then_some(file)
        })
        .collect();
    // the names that nobody leaves are not free
    let kept = known
        .iter()
        .zip(&to)
        .filter(|(known, to)| !known.lost && to.is_none());
    claimed.extend(kept.map(|(known, _)| known.file.path.as_path()));
    for (known, to) in known.iter().zip(&mut to) {
        let there = at.get(known.file.path.as_path()).copied();
        if known.lost && to.is_none() {
            *to = there.filter(|file| file.is_as_it_was(&known.file) && claimed.insert(file.path.as_path()));
        }
    }
    to
}

/// A sheet that was opened, or why it was not.
type Sheet = Result<cue::Opened, Unread>;

fn now_in_nanos() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos() as i64)
}

/// Reads a file the way the player will. A failure is the file's own only when it is sure to be: anything else is
/// tried again the next time.
fn read_file(path: &Path) -> Result<Info, Unread> {
    // a picture with the name of a song opens as a video with one frame
    let mut start = [0; 32];
    let begins = fs::File::open(path).and_then(|mut file| io::Read::read(&mut file, &mut start));
    if begins.is_ok_and(|read| cover::extension_of_bytes(&start[..read]).is_some()) {
        return Err(Unread::bad("not-media"));
    }
    probe::probe_and_measure(path).map_err(|_| match failure::diagnose(path) {
        Failure::NotMedia => Unread::bad("not-media"),
        Failure::Elsewhere => Unread::bad("elsewhere"),
        // a disk that gives back only a part of the file looks the same
        Failure::Damaged if comes_whole(path) => Unread::bad("damaged"),
        Failure::Damaged | Failure::Missing | Failure::Unreadable => Unread::again("unreadable"),
        Failure::Unsupported(format) => Unread::again(&format!("unsupported:{}", format.unwrap_or_default())),
        Failure::PastEnd | Failure::Other => Unread::again("other"),
    })
}

/// Whether the disk gives back all of the file, in a time that leaves some of [`PATIENCE`].
fn comes_whole(path: &Path) -> bool {
    let begun = Instant::now();
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut part = vec![0; 1 << 20];
    loop {
        match io::Read::read(&mut file, &mut part) {
            Ok(0) => return true,
            Ok(_) if begun.elapsed() < PATIENCE / 3 => {}
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `inode` with `size`, made at `created`, on the disk 1.
    fn file(path: &str, inode: i64, size: i64, created: Option<i64>) -> File {
        File {
            path: path.into(),
            size,
            modified: 1,
            device: 1,
            inode,
            created,
        }
    }

    fn pass(report: Report) -> Pass {
        Pass {
            kept: Arc::default(),
            given: None,
            closed: Arc::default(),
            home: PathBuf::new(),
            patience: PATIENCE,
            read: Arc::new(read_file),
            report,
            told: Arc::default(),
            pace: None,
            watch: None,
            remote: HashMap::new(),
            silent: HashMap::new(),
            tried: HashMap::new(),
            all: None,
        }
    }

    #[test]
    fn what_goes_while_it_is_looked_for_was_seen_to_go_and_a_link_to_nowhere_was_not_seen() {
        let folder = tempfile::tempdir().unwrap();
        let link = folder.path().join("link.mp3");
        std::os::unix::fs::symlink("nowhere", &link).unwrap();
        let mut pass = pass(Report::default());
        let mut found = Found::default();
        // they were listed, and then deleted
        let gone = ["file.mp3", "folder"].map(|name| folder.path().join(name));
        let entries = [&gone[..], std::slice::from_ref(&link)].concat();
        assert!(matches!(
            pass.take(folder.path(), entries, &mut found, &mut 0),
            Ok(true)
        ));
        assert_eq!(pass.report.unseen, [link]);
        // the same for one that was seen to be a folder
        pass.report.unseen.clear();
        let meta = fs::metadata(folder.path()).unwrap();
        assert!(matches!(pass.walk(&gone[1], &meta, &mut found, &mut 0), Ok(true)));
        assert!(pass.report.unseen.is_empty() && found.listed.is_empty());
        // another folder in its place, as when a disk goes, was not seen
        let other = folder.path().join("other");
        fs::create_dir(&other).unwrap();
        assert!(matches!(pass.walk(&other, &meta, &mut found, &mut 0), Ok(false)));
        assert_eq!(pass.report.unseen, [other]);
        assert!(found.listed.is_empty());
    }

    /// Looks at a folder whose song `goes` in a way while it is looked at, and gives what was not seen and what was.
    fn gone_meanwhile(goes: fn(&Path)) -> (Pass, Found, PathBuf, tempfile::TempDir) {
        let all = tempfile::tempdir().unwrap();
        let place = all.path().join("place");
        fs::create_dir(&place).unwrap();
        fs::write(place.join("a.mp3"), "").unwrap();
        let meta = fs::metadata(&place).unwrap();
        let (mut pass, mut found) = (pass(Report::default()), Found::default());
        // the change comes when the answer about the listing is in and nothing in it was looked at
        AFTER_THE_LIST.set(Some(goes));
        assert!(pass.walk(&place, &meta, &mut found, &mut 0).is_ok());
        (pass, found, place, all)
    }

    #[test]
    fn a_disk_that_goes_while_it_is_looked_at_was_not_seen() {
        let (pass, found, place, _all) =
            gone_meanwhile(|place| fs::remove_file(place.join("a.mp3")).unwrap());
        assert!(pass.report.unseen.is_empty());
        assert!(found.listed[&place].any, "deleted from a folder that stays");
        let (pass, _, place, _all) = gone_meanwhile(|place| {
            fs::rename(place, place.with_extension("aside")).unwrap();
            fs::create_dir(place).unwrap();
        });
        assert_eq!(pass.report.unseen, [place]);
        let (pass, found, _, _all) = gone_meanwhile(|place| fs::remove_dir_all(place).unwrap());
        assert!(pass.report.unseen.is_empty() && found.listed.is_empty());
    }

    #[test]
    fn a_folder_that_lists_nothing_with_an_error_is_not_empty() {
        let folder = tempfile::tempdir().unwrap();
        let place = folder.path();
        let meta = fs::metadata(place).unwrap();
        let itself = File::of(place, &meta);
        let song = Known {
            folder: Some(1),
            ..known(file(place.join("a.mp3").to_str().unwrap(), 7, 100, Some(5)))
        };
        let before = Folder {
            path: place.to_owned(),
            inode: itself.inode,
            created: itself.created,
            parent: None,
            apart: false,
        };
        let folders = HashMap::from([(1, before)]);
        for (error, presence) in [
            (None, Presence::Gone),
            (Some(io::Error::from(io::ErrorKind::TimedOut)), Presence::Away),
        ] {
            let (mut pass, mut found) = (pass(Report::default()), Found::default());
            LISTS_BADLY.set(error);
            assert!(pass.walk(place, &meta, &mut found, &mut 0).is_ok());
            let now = pass.follow(
                std::slice::from_ref(&song),
                &folders,
                &HashMap::new(),
                &found,
                &HashMap::new(),
            );
            assert_eq!(now[0].presence, presence);
        }
    }

    #[test]
    fn a_folder_with_no_date_of_its_own_proves_nothing_deleted() {
        for (created, presence) in [
            (Some(5), Presence::Gone),
            // as every disk of the kind that keeps no date for its root
            (Some(0), Presence::Away),
            (None, Presence::Away),
        ] {
            let listed = Listed {
                any: true,
                itself: Some(file("/m", 1, 0, created)),
            };
            let found = Found {
                listed: HashMap::from([("/m".into(), listed)]),
                ..Found::default()
            };
            let folder = Folder {
                path: "/m".into(),
                inode: 1,
                created,
                parent: None,
                apart: false,
            };
            let before = Known {
                presence: Presence::Away,
                folder: Some(1),
                ..known(file("/m/a.mp3", 7, 100, Some(5)))
            };
            let folders = HashMap::from([(1, folder)]);
            let now =
                pass(Report::default()).follow(&[before], &folders, &HashMap::new(), &found, &HashMap::new());
            assert_eq!(now[0].presence, presence, "{created:?}");
        }
    }

    fn known(file: File) -> Known {
        Known {
            id: 1,
            lost: false,
            file,
            added: 0,
            state: State::Read,
            failure: None,
            presence: Presence::Here,
            folder: None,
        }
    }

    #[test]
    fn a_file_still_at_its_path_as_it_was_does_not_move_whatever_number_its_disk_gives_it() {
        // copied together: one date of creation for all, or none; the disk gave the numbers again, in another order
        for created in [Some(5), None] {
            let songs = |numbers: [i64; 3]| {
                let named = ["/m/a.mp3", "/m/b.mp3", "/m/c.mp3"].into_iter().zip(numbers);
                named
                    .zip(100..)
                    .map(|((path, number), size)| file(path, number, size, created))
            };
            let files: Vec<File> = songs([2, 3, 1]).collect();
            let at = files.iter().map(|file| (file.path.as_path(), file)).collect();
            let before: Vec<Known> = songs([1, 2, 3]).map(known).collect();
            assert_eq!(
                moves(&before, &[None; 3], &files, &at, &HashMap::new()),
                [None; 3],
                "{created:?}"
            );
        }
    }

    #[test]
    fn songs_changed_elsewhere_do_not_take_the_place_of_one_another() {
        // with other sizes now, on a disk that numbers its files again
        let before = [("/m/a.mp3", 1, 100), ("/m/b.mp3", 2, 200)]
            .map(|(path, number, size)| known(file(path, number, size, Some(5))));
        let now = |a, b| {
            [
                file("/m/a.mp3", a, 101, Some(5)),
                file("/m/b.mp3", b, 201, Some(5)),
                // one the library does not know
                file("/m/c.mp3", 1, 300, Some(5)),
            ]
        };
        // the last one: b was deleted, and what is left has its number
        for files in [&now(2, 1)[..2], &now(2, 3), &now(2, 1)[..1]] {
            let at = files.iter().map(|file| (file.path.as_path(), file)).collect();
            assert_eq!(
                moves(&before, &[None; 2], files, &at, &HashMap::new()),
                [None, None]
            );
        }
    }

    #[test]
    fn songs_copied_together_and_then_changed_and_renamed_are_the_same_on_their_own_disk() {
        let before = [("/m/a.mp3", 1), ("/m/b.mp3", 2), ("/m/c.mp3", 3)]
            .map(|(path, number)| known(file(path, number, 100, Some(5))));
        let files = [("/m/2.mp3", 2), ("/m/1.mp3", 1)].map(|(path, number)| file(path, number, 120, Some(5)));
        let at = files.iter().map(|file| (file.path.as_path(), file)).collect();
        let to = moves(&before, &[Some(1); 3], &files, &at, &HashMap::new());
        assert_eq!(to, [Some(&files[1]), Some(&files[0]), None]);
        assert_eq!(
            moves(&before, &[None; 3], &files, &at, &HashMap::new()),
            [None; 3],
            "and on no other"
        );
    }

    #[test]
    fn files_of_one_number_and_instant_on_two_subvolumes_are_two_songs() {
        let on = |device, path: &str, size| File {
            device,
            ..file(path, 7, size, Some(5))
        };
        let folder = |path: &str, inode, parent| Folder {
            path: path.into(),
            inode,
            created: Some(9),
            parent,
            apart: parent.is_some(),
        };
        // each in its subvolume, which has another number each time the computer starts: they may change places
        let folders = HashMap::from([
            (1, folder("/m", 10, None)),
            (2, folder("/m/A", 256, Some(1))),
            (3, folder("/m/B", 256, Some(1))),
        ]);
        let song = |id, device, path: &str| Known {
            id,
            folder: Some(id),
            ..known(on(device, path, 100))
        };
        let (in_a, in_b) = (song(2, 20, "/m/A/a.mp3"), song(3, 30, "/m/B/a.mp3"));
        let look = |before: &[Known], (a, b), keeps, files: Vec<File>| {
            let listed = |path: &str, device, inode| {
                let itself = Some(File {
                    device,
                    ..file(path, inode, 0, Some(9))
                });
                (PathBuf::from(path), Listed { any: true, itself })
            };
            let found = Found {
                files,
                listed: [
                    listed("/m", 1, 10),
                    listed("/m/A", a, 256),
                    listed("/m/B", b, 256),
                ]
                .into(),
                keeping: [(1, true), (a, keeps), (b, keeps)].into(),
                ..Found::default()
            };
            let now =
                pass(Report::default()).follow(before, &folders, &HashMap::new(), &found, &HashMap::new());
            let told = |now: &Known| (now.file.path.to_str().unwrap().to_owned(), now.presence);
            now.iter().map(told).collect::<Vec<_>>()
        };
        let here = |path: &str| (path.to_owned(), Presence::Here);
        let gone = |path: &str| (path.to_owned(), Presence::Gone);
        for numbers in [(20, 30), (30, 20), (40, 50)] {
            let (a, b) = numbers;
            // both renamed, and changed to one size
            let both = vec![on(b, "/m/B/b.mp3", 120), on(a, "/m/A/b.mp3", 120)];
            let now = look(&[in_a.clone(), in_b.clone()], numbers, true, both);
            assert_eq!(now, [here("/m/A/b.mp3"), here("/m/B/b.mp3")], "{numbers:?}");
            // one was deleted, and its copy in the other subvolume, as it was, is not it
            for size in [100, 120] {
                let copy = vec![on(b, "/m/B/new.mp3", size)];
                let now = look(std::slice::from_ref(&in_a), numbers, true, copy);
                assert_eq!(now, [gone("/m/A/a.mp3")], "{numbers:?} {size}");
            }
        }
        // where the numbers are not kept, one that changed is not known again
        let changed = vec![on(20, "/m/A/b.mp3", 120)];
        let now = look(std::slice::from_ref(&in_a), (20, 30), false, changed);
        assert_eq!(now, [gone("/m/A/a.mp3")]);
    }

    #[test]
    fn a_link_to_a_disk_that_has_another_number_now_is_another_song() {
        let far = |device, path: &str| File {
            device,
            ..file(path, 7, 100, Some(5))
        };
        let same = |device| {
            let files = [far(device, "/m/b.mp3")];
            let at = HashMap::from([(files[0].path.as_path(), &files[0])]);
            let linked = HashMap::from([(files[0].identity(), &files[0])]);
            // the folder is on a disk of its own, the first
            moves(&[known(far(2, "/m/a.mp3"))], &[Some(1)], &files, &at, &linked)[0].is_some()
        };
        assert!(same(2));
        assert!(!same(3), "nothing tells that disk from another");
    }

    #[test]
    fn the_disk_of_a_song_is_told_by_a_folder_it_was_in() {
        let folder = |path: &str, inode, parent, apart| Folder {
            path: path.into(),
            inode,
            created: Some(9),
            parent,
            apart,
        };
        let folders = HashMap::from([
            (1, folder("/m", 10, None, false)),
            (2, folder("/m/disk", 2, Some(1), true)),
            (3, folder("/m/disk/Rio", 30, Some(2), false)),
        ]);
        let song = Known {
            folder: Some(3),
            ..known(file("/m/disk/Rio/a.mp3", 7, 100, Some(5)))
        };
        let own = |listed: &[(&str, i64, i64)]| {
            let listed = listed.iter().map(|&(path, inode, device)| {
                let itself = File {
                    device,
                    ..file(path, inode, 0, Some(9))
                };
                let listed = Listed {
                    any: true,
                    itself: Some(itself),
                };
                (path.into(), listed)
            });
            let found = Found {
                listed: listed.collect(),
                keeping: [(1, true), (4, true)].into(),
                ..Found::default()
            };
            own_disks(std::slice::from_ref(&song), &folders, &found)[0]
        };
        let all = [("/m", 10, 1), ("/m/disk", 2, 4), ("/m/disk/Rio", 30, 4)];
        assert_eq!(own(&all), Some(4));
        assert_eq!(own(&all[..2]), Some(4), "the folder has another name now");
        assert_eq!(
            own(&all[..1]),
            None,
            "the disk is out, and the one above is another"
        );
        assert_eq!(
            own(&[all[0], ("/m/disk", 77, 4)]),
            None,
            "another disk is in its place"
        );
    }

    #[test]
    fn of_two_songs_equal_in_all_but_their_numbers_the_one_with_the_name_has_the_row() {
        // a was deleted and b took its name, or the disk numbered them again: nothing tells which
        let before =
            [("/m/a.mp3", 1), ("/m/b.mp3", 2)].map(|(path, number)| known(file(path, number, 100, Some(5))));
        let files = [file("/m/a.mp3", 2, 100, Some(5))];
        let at = HashMap::from([(files[0].path.as_path(), &files[0])]);
        assert_eq!(
            moves(&before, &[None; 2], &files, &at, &HashMap::new()),
            [None, None]
        );
    }

    /// Whether `before` is what has the name `now`, when only that one is found.
    fn goes(before: File, own: Option<i64>, now: &File) -> bool {
        let files = [now.clone()];
        let at = HashMap::from([(files[0].path.as_path(), &files[0])]);
        moves(&[known(before)], &[own], &files, &at, &HashMap::new())[0].is_some()
    }

    #[test]
    fn what_left_the_library_stays_out_whatever_keeps_its_folder_from_being_seen() {
        let folder = PathBuf::from("/m");
        let refused = |why| Report {
            refused: vec![(folder.clone(), why)],
            ..Report::default()
        };
        let unseen = Report {
            unseen: vec![folder.clone()],
            ..Report::default()
        };
        let empty = Listed {
            any: false,
            itself: Some(file("/m", 1, 0, Some(1))),
        };
        let empty = HashMap::from([(folder.clone(), empty)]);
        // the sheet that describes the file does not open for now
        let sheet = HashMap::from([(PathBuf::from("/m/a.cue"), Err(Unread::again("sheet")))]);
        for (how, report, listed, sheets) in [
            (
                "missing",
                refused(NoFolder::Missing),
                HashMap::new(),
                HashMap::new(),
            ),
            (
                "closed",
                refused(NoFolder::Unreadable),
                HashMap::new(),
                HashMap::new(),
            ),
            (
                "silent",
                refused(NoFolder::DoesNotAnswer),
                HashMap::new(),
                HashMap::new(),
            ),
            ("not seen whole", unseen, HashMap::new(), HashMap::new()),
            ("empty", Report::default(), empty, HashMap::new()),
            (
                "with its sheet",
                refused(NoFolder::Missing),
                HashMap::new(),
                sheet,
            ),
        ] {
            let found = Found {
                listed,
                ..Found::default()
            };
            let mut gone = known(file("/m/a.flac", 7, 100, Some(5)));
            let mut here = known(file("/m/b.flac", 8, 100, Some(6)));
            gone.presence = Presence::Gone;
            let pass = pass(report);
            let now = pass.follow(
                &[gone, here.clone()],
                &HashMap::new(),
                &HashMap::new(),
                &found,
                &sheets,
            );
            assert_eq!(now[0].presence, Presence::Gone, "{how}");
            here.presence = Presence::Away;
            assert_eq!(now[1], here, "{how}");
        }
    }

    #[test]
    fn a_file_with_the_name_of_another_tells_nothing_of_the_disk() {
        let tells = |before: File, now: File| {
            let files = [now];
            let at = HashMap::from([(files[0].path.as_path(), &files[0])]);
            !disks(&[known(before)], &files, &at).is_empty()
        };
        let a = |inode, size, created| file("/m/a", inode, size, created);
        assert!(tells(a(7, 100, Some(5)), a(7, 120, Some(5))));
        assert!(!tells(a(7, 100, Some(5)), a(7, 100, Some(6))));
        // where the disk does not keep the date it was made
        assert!(tells(a(7, 100, None), a(8, 100, None)));
        assert!(!tells(a(7, 100, None), a(7, 120, None)));
    }

    #[test]
    fn a_name_that_somebody_known_has_is_not_given_back() {
        let lost = Known {
            lost: true,
            ..known(file("/m/a", 7, 100, Some(5)))
        };
        // a third file, of which nothing is proved, but that it has the size and the date of the first
        let files = [file("/m/a", 9, 100, Some(9))];
        let at = HashMap::from([(files[0].path.as_path(), &files[0])]);
        let owner = known(file("/m/a", 8, 120, Some(6)));
        assert_eq!(
            moves(&[lost.clone(), owner], &[None; 2], &files, &at, &HashMap::new()),
            [None, None]
        );
        assert_eq!(
            moves(&[lost], &[None], &files, &at, &HashMap::new()),
            [Some(&files[0])]
        );
    }

    #[test]
    fn thousands_of_names_in_a_chain_take_no_time() {
        const MANY: i64 = 20_000;
        let named = |name: i64, inode| file(&format!("/m/{name:05}"), inode, 100, Some(inode));
        let before: Vec<_> = (0..MANY).map(|one| known(named(one, one))).collect();
        // each has the name of the next, and the last one was written over
        let files: Vec<_> = (0..MANY - 1).map(|one| named(one + 1, one)).collect();
        let at = files.iter().map(|file| (file.path.as_path(), file)).collect();
        let begun = Instant::now();
        let to = moves(
            &before,
            &vec![Some(1); before.len()],
            &files,
            &at,
            &HashMap::new(),
        );
        assert!(begun.elapsed() < Duration::from_secs(2), "{:?}", begun.elapsed());
        assert!(
            to[..files.len()]
                .iter()
                .zip(&files)
                .all(|(to, file)| *to == Some(file))
        );
        assert_eq!(to[files.len()], None);
    }

    #[test]
    fn the_number_of_a_deleted_file_given_to_another_one_is_not_taken_for_a_new_name() {
        let a = |created| file("/m/a", 7, 100, created);
        // the disk keeps the date the file was made
        assert!(goes(a(Some(5)), None, &file("/m/b", 7, 100, Some(5))));
        assert!(
            goes(a(Some(5)), Some(1), &file("/m/b", 7, 120, Some(5))),
            "and new tags"
        );
        assert!(
            !goes(a(Some(5)), None, &file("/m/b", 7, 120, Some(5))),
            "on a disk not known"
        );
        assert!(!goes(a(Some(5)), Some(1), &file("/m/b", 7, 100, Some(6))));
        // no date at all, as an old disk may give to all it has
        assert!(goes(a(Some(0)), Some(1), &file("/m/b", 7, 100, Some(0))));
        assert!(!goes(a(Some(0)), Some(1), &file("/m/b", 7, 120, Some(0))));
        assert!(!goes(a(Some(5)), None, &file("/m/b", 7, 100, Some(6))));
        // it does not: the size and the date have to be the same
        assert!(goes(a(None), None, &file("/m/b", 7, 100, None)));
        assert!(!goes(a(None), None, &file("/m/b", 7, 120, None)));
        // a disk that came with another number
        let other = |size, created| File {
            device: 2,
            ..file("/m/b", 7, size, created)
        };
        assert!(goes(a(Some(5)), None, &other(100, Some(5))));
        assert!(!goes(a(Some(5)), None, &other(120, Some(5))));
        assert!(!goes(a(None), None, &other(100, None)));
    }
}
