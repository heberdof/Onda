//! Keeps the Fila from one session to the next: it is read once when Onda opens, and written on a thread of its own when
//! it changes, when the sound stops, and now and then while it plays.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gtk4::{gio, glib};
use rusqlite::ErrorCode;

use crate::{
    failure::absent,
    library::{KeptFila, Library, Problem, damaged},
    opener::Opener,
    player::{Event, Player, State},
};

/// How often the place is written while the music plays: what a computer that loses its power forgets.
const EVERY: Duration = Duration::from_secs(10);

/// How long the Fila waits, at the opening, to know which of its files are there.
const SOON: Duration = Duration::from_millis(700);

/// How often the files that were not there are looked for, while there is any: a disk may be plugged in.
const LOOK: Duration = Duration::from_secs(3);

/// How many times the library is asked for when another Onda, or the reading of the folders, has it. Each waits by itself.
const TRIES: u32 = 10;

/// How long closing the program waits for the disk.
const LAST: Duration = Duration::from_secs(3);

enum Write {
    Fila(KeptFila),
    Place(Option<usize>, u64),
    Close(Sender<()>),
}

pub struct Keeper(Rc<Inner>);

struct Inner {
    player: Player,
    /// None until the Fila of the last session was read, and when it could not be: then nothing is written over it.
    writer: RefCell<Option<Sender<Write>>>,
    /// The writer has not written the whole Fila as it is, and asks for it.
    asks: Arc<AtomicBool>,
    /// [`Player::changes`] when the whole Fila was last given to the writer.
    given: Cell<u64>,
    /// The current track of the last writing.
    current: Cell<Option<usize>>,
    /// What the files said of the tracks changed since then.
    said: Cell<bool>,
    /// The person moved in the track since then.
    moved: Cell<bool>,
    last: Cell<Instant>,
}

impl Keeper {
    /// Reads the Fila kept under `data_home`, off the thread of the window, and gives it to `opener`; from then on keeps
    /// the one of `player`.
    pub fn start(data_home: &Path, player: &Player, opener: &Rc<Opener>) -> Self {
        let asks = Arc::new(AtomicBool::new(false));
        let inner = Rc::new(Inner {
            player: player.clone(),
            writer: RefCell::default(),
            asks: asks.clone(),
            given: Cell::default(),
            current: Cell::default(),
            said: Cell::default(),
            moved: Cell::default(),
            last: Cell::new(Instant::now()),
        });
        let weak = Rc::downgrade(&inner);
        player.connect(move |event| {
            if let Some(inner) = weak.upgrade() {
                inner.hear(event);
            }
        });
        opener.wait_for_the_kept();
        let home = data_home.to_owned();
        let reading = gio::spawn_blocking({
            let home = home.clone();
            move || read(&home)
        });
        let (weak, opener) = (Rc::downgrade(&inner), Rc::downgrade(opener));
        let context = glib::MainContext::ref_thread_default();
        context.spawn_local(async move {
            let found = reading.await.ok().flatten();
            let (Some(inner), Some(opener)) = (weak.upgrade(), opener.upgrade()) else {
                return;
            };
            let (library, mut kept) = found.unzip();
            // which files are not there is known before the Fila is shown, so that nothing tries to read them; a disk
            // that takes long to say does not hold the Fila
            let files = kept.iter().flat_map(|kept| &kept.tracks);
            let files = (0..).zip(files.map(|track| track.path.clone())).collect();
            let mut looking = gio::spawn_blocking(move || missing(files));
            let soon = glib::future_with_timeout(SOON, &mut looking).await;
            let soon = soon.map(Result::unwrap_or_default).ok();
            if let (Some(kept), Some(absent)) = (&mut kept, &soon) {
                for (at, why) in absent {
                    kept.tracks[*at as usize].lose(why);
                }
            }
            let numbers = opener.kept_came(kept);
            // not before the Fila is in, with its place: what is said of it on its way in would be written over it
            if let Some(library) = library {
                let (writer, writes) = channel();
                std::thread::Builder::new()
                    .name("onda-fila".into())
                    .spawn(move || write(&home, library, &writes, &asks))
                    .expect("the thread that keeps the Fila starts");
                *inner.writer.borrow_mut() = Some(writer);
                if !inner.player.is_empty() {
                    inner.give_fila();
                }
            }
            let late = soon.is_none();
            let absent = match soon {
                Some(absent) => absent,
                None => looking.await.unwrap_or_default(),
            };
            let numbered = absent.into_iter();
            let mut absent: HashMap<u64, String> = numbered
                .filter_map(|(at, why)| Some((*numbers.get(at as usize)?, why)))
                .collect();
            if late && !absent.is_empty() {
                inner.player.mark_missing(&absent);
            }
            // the kernel tells of a folder that comes only to who watches the ones above it, and of each kind of disk in
            // its own way: a look at the folders of what is missing costs less than all that
            let (weak, to_tell) = (Rc::downgrade(&inner), Rc::downgrade(&opener));
            drop((inner, opener));
            loop {
                glib::timeout_future(LOOK).await;
                let Some((marked, gone)) = weak.upgrade().map(|inner| inner.player.marked()) else {
                    return;
                };
                if marked.is_empty() {
                    absent.clear();
                    continue;
                }
                let ids: Vec<u64> = marked.iter().map(|(id, _)| *id).collect();
                // one look at a time: a disk that does not answer is not asked again
                let Ok(now) = gio::spawn_blocking(move || missing(marked)).await else {
                    continue;
                };
                // only what was seen to be away, here or when it was to play, comes back: a file that is there and does
                // not play keeps its mark
                let back: HashSet<u64> = ids
                    .into_iter()
                    .filter(|id| (absent.contains_key(id) || gone.contains(id)) && !now.contains_key(id))
                    .collect();
                absent = now;
                if let Some(opener) = to_tell.upgrade().filter(|_| !back.is_empty()) {
                    opener.came_back(&back);
                }
            }
        });
        let weak = Rc::downgrade(&inner);
        context.spawn_local(async move {
            loop {
                glib::timeout_future(Duration::from_secs(1)).await;
                let Some(inner) = weak.upgrade() else { return };
                inner.tick(Instant::now());
            }
        });
        Self(inner)
    }

    /// The clock, once a second; a test calls it with the time it wants.
    pub fn tick(&self, now: Instant) {
        self.0.tick(now);
    }

    /// The program ends: the Fila is written as it is now.
    pub fn close(&self) {
        self.0.give_fila();
        let Some(writer) = self.0.writer.take() else {
            return;
        };
        let (done, written) = channel();
        if writer.send(Write::Close(done)).is_ok() {
            let _ = written.recv_timeout(LAST);
        }
    }
}

impl Inner {
    fn hear(&self, event: &Event) {
        match event {
            Event::Queue if self.player.changes() == self.given.get() => self.said.set(true),
            Event::Queue | Event::Playback => self.give_fila(),
            Event::Current(_) | Event::State(State::Paused | State::Stopped) => self.give_place(),
            Event::Seeked(_) => self.moved.set(true),
            _ => {}
        }
    }

    fn tick(&self, now: Instant) {
        if now.saturating_duration_since(self.last.get()) < EVERY {
            return;
        }
        self.last.set(now);
        if self.said.get() || self.asks.load(Ordering::Relaxed) {
            self.give_fila();
        } else if self.moved.get() || self.player.state() == State::Playing {
            self.give_place();
        }
    }

    fn give(&self, what: impl FnOnce() -> Write) {
        if let Some(writer) = &*self.writer.borrow() {
            let _ = writer.send(what());
        }
    }

    fn give_fila(&self) {
        self.give(|| {
            self.asks.store(false, Ordering::Relaxed);
            self.given.set(self.player.changes());
            self.current.set(self.player.current());
            self.said.set(false);
            self.moved.set(false);
            Write::Fila(self.player.to_keep())
        });
    }

    fn give_place(&self) {
        let current = self.player.current();
        // a track that starts is at its beginning; one that is starting again says where it is in a moment
        let place = self.player.place_to_keep();
        let Some(place) = place.or((current != self.current.get()).then_some(0)) else {
            return;
        };
        self.give(|| {
            self.current.set(current);
            self.moved.set(false);
            Write::Place(current, place)
        });
    }
}

/// The library, when it can be used, and the Fila in it. None when it cannot be read, for one is there that must not be
/// written over.
fn read(data_home: &Path) -> Option<(Option<Library>, KeptFila)> {
    let mut tries = 0;
    let found = loop {
        tries += 1;
        // it may get busy between the opening and the reading
        let found = Library::open_unless_damaged(data_home).and_then(|library| {
            let kept = library.fila()?;
            Ok((Some(library), kept))
        });
        match found {
            Err(Problem::Database(error)) if is_busy(&error) && tries < TRIES => {
                std::thread::sleep(Duration::from_millis(100));
            }
            found => break found,
        }
    };
    match found {
        Ok(found) => Some(found),
        // whoever reads the folders sets it aside and tells the person: nothing in it is lost
        Err(Problem::Database(error)) if damaged(&error) => Some((None, KeptFila::default())),
        Err(problem) => {
            eprintln!("koema-onda: the Fila is not kept: {problem:?}");
            None
        }
    }
}

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

/// Of the files of `tracks`, each with a number, the ones that are not there, with what the system says of each.
fn missing(tracks: Vec<(u64, PathBuf)>) -> HashMap<u64, String> {
    // a disk that is not there is asked for once for each folder, not for each song
    let mut folders: HashMap<PathBuf, Option<String>> = HashMap::new();
    tracks
        .into_iter()
        .filter_map(|(id, path)| {
            let folder = path.parent()?;
            if !folders.contains_key(folder) {
                folders.insert(folder.to_owned(), absent(folder));
            }
            let why = folders[folder].clone().or_else(|| absent(&path))?;
            Some((id, why))
        })
        .collect()
}

/// Writes what comes until the program closes: of what waits, only the last.
fn write(data_home: &Path, mut library: Option<Library>, writes: &Receiver<Write>, asks: &AtomicBool) {
    let mut list = 0;
    while let Ok(first) = writes.recv() {
        let (mut fila, mut place, mut closing) = (None, None, None);
        for one in std::iter::once(first).chain(writes.try_iter()) {
            match one {
                Write::Fila(newer) => (fila, place) = (Some(newer), None),
                Write::Place(current, position) => place = Some((current, position)),
                Write::Close(done) => closing = Some(done),
            }
        }
        if let (Some(fila), Some((current, position))) = (&mut fila, place) {
            (fila.current, fila.position) = (current, position);
            place = None;
        }
        // the number changes before the writing: after one that fails, no place goes to the Fila of before
        if fila.is_some() {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            list = now.map_or(list + 1, |now| now.as_nanos() as i64);
        }
        let attempt = |library: &mut Option<Library>| {
            let library = match library {
                Some(library) => library,
                // a damaged one is set aside by whoever reads the folders, who tells the person
                none => none.insert(Library::open_unless_damaged(data_home)?),
            };
            if let Some(fila) = &fila {
                library.keep_fila(fila, list)?;
            }
            match place {
                Some((current, position)) => library.keep_place(current, position, list),
                None => Ok(true),
            }
        };
        let was_open = library.is_some();
        let mut written: Result<bool, Problem> = attempt(&mut library);
        if written.is_err() && was_open {
            // the file it had open may have been set aside meanwhile, and SQLite does not write in one that moved
            library = None;
            written = attempt(&mut library);
        }
        if !matches!(written, Ok(true)) {
            asks.store(true, Ordering::Relaxed);
        }
        if written.is_err() {
            library = None;
        }
        if let Some(done) = closing {
            let _ = done.send(());
            return;
        }
    }
}
