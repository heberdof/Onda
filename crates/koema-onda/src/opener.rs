//! Opening: what files, folders and lists hold is found on a thread of its own (a network folder may take long to
//! answer, or never do), and becomes tracks of the Fila on the main loop. Another thread then reads them one by one
//! (tags, length, cover, or why a file does not play) and hands what it found back. The person's files are only read.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Condvar, Mutex, Weak,
        mpsc::{TryRecvError, channel},
    },
    time::{Duration, Instant},
};

use gtk4::gio;

use crate::{
    cue, failure,
    i18n::{fill, gettext, ngettext},
    library::KeptFila,
    m3u,
    player::{Before, Commands, Event, Player, State},
    probe,
    scan::{self, Why},
    track::Track,
};

/// The files waiting to be read, in the order they will be, and whether the reader should stop.
#[derive(Default)]
struct Waiting {
    files: VecDeque<Track>,
    /// The number of the one being read.
    reading: Option<u64>,
    closed: bool,
}

#[derive(Default)]
struct Jobs {
    waiting: Mutex<Waiting>,
    wake: Condvar,
}

impl Jobs {
    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting
            .lock()
            .expect("the reader's list is never held across a panic")
    }

    fn push(&self, track: Track) {
        self.lock().files.push_back(track);
        self.wake.notify_one();
    }

    /// `track` is read before every other file that waits (one that was waiting moves up), if it is not being read.
    fn first(&self, track: Track) {
        let mut waiting = self.lock();
        if waiting.reading == Some(track.id) {
            return;
        }
        waiting.files.retain(|waiting| waiting.id != track.id);
        waiting.files.push_front(track);
        drop(waiting);
        self.wake.notify_one();
    }

    /// The tracks of `ids`, in this order, are read before every other file that waits. One that does not wait (it was
    /// read, or is being read) stays as it is.
    fn move_up(&self, ids: &[u64]) {
        let mut waiting = self.lock();
        for id in ids.iter().rev() {
            if let Some(at) = waiting.files.iter().position(|track| track.id == *id)
                && let Some(track) = waiting.files.remove(at)
            {
                waiting.files.push_front(track);
            }
        }
    }

    /// The next file to read; none when the reader is to stop.
    fn next(&self) -> Option<Track> {
        let mut waiting = self.lock();
        waiting.reading = None;
        loop {
            if waiting.closed {
                return None;
            }
            if let Some(track) = waiting.files.pop_front() {
                waiting.reading = Some(track.id);
                return Some(track);
            }
            waiting = self
                .wake
                .wait(waiting)
                .expect("the reader's list is never held across a panic");
        }
    }
}

/// For how long an opening waits for one that was asked for before it and was not read yet.
const PATIENCE: Duration = Duration::from_secs(2);

/// An opening that takes longer than this goes to the Fila and does not play by itself: the person has moved on.
const SURPRISE: Duration = Duration::from_secs(30);

/// An opening that takes this long is told of: the person starts to doubt that it was asked for.
pub const SLOW: Duration = Duration::from_secs(1);

/// An opening whose files are being found, or were and wait for their turn.
struct Opening {
    number: u64,
    asked: Instant,
    /// What the person had done to the player when it was asked for.
    commands: Commands,
    play: bool,
    /// One asked for after it went to the Fila before it.
    late: bool,
    found: Option<(Vec<Track>, String)>,
    opened: Box<dyn FnOnce(Opened)>,
}

struct Openings {
    player: Player,
    jobs: Arc<Jobs>,
    waiting: RefCell<Vec<Opening>>,
    asked: Cell<u64>,
    /// The newest opening that started to play.
    played: Cell<u64>,
    /// The Fila of an earlier session is on its way: what is opened goes after it.
    kept_comes: Cell<bool>,
    /// What else waits for it, in the order it was asked for.
    after_the_kept: RefCell<Vec<Box<dyn FnOnce()>>>,
}

impl Openings {
    /// Puts in the Fila what was found, in the order it was asked for.
    fn deliver(&self) {
        while let Some(opening) = self.next() {
            let (tracks, said) = opening.found.unwrap_or_default();
            let first = self.player.append(tracks);
            if let Some(first) = first {
                for track in self.player.tracks().into_iter().skip(first) {
                    self.jobs.push(track);
                }
            }
            let late = opening.late;
            let too_late = opening.asked.elapsed() >= SURPRISE;
            (opening.opened)(Opened {
                first,
                said,
                late,
                unplayed: opening.play && too_late && first.is_some(),
            });
            // what the person asked for last is what plays
            if opening.play
                && !too_late
                && opening.commands == self.player.commands()
                && opening.number > self.played.get()
                && let Some(first) = first
            {
                self.played.set(opening.number);
                self.player.play_index(first);
            }
        }
    }

    /// The next opening whose turn it is.
    fn next(&self) -> Option<Opening> {
        let mut waiting = self.waiting.borrow_mut();
        // the Fila was emptied, and what was on its way to it goes too
        let cleared = self.player.commands().cleared;
        waiting.retain(|opening| opening.commands.cleared == cleared);
        if self.kept_comes.get() {
            return None;
        }
        let at = waiting.iter().position(|opening| opening.found.is_some())?;
        let (before, from) = waiting.split_at_mut(at);
        if before.iter().any(|opening| !opening.late) && from[0].asked.elapsed() < PATIENCE {
            return None;
        }
        before.iter_mut().for_each(|opening| opening.late = true);
        Some(waiting.remove(at))
    }
}

pub struct Opener {
    openings: Rc<Openings>,
}

impl Drop for Opener {
    fn drop(&mut self) {
        let jobs = &self.openings.jobs;
        jobs.lock().closed = true;
        jobs.wake.notify_one();
    }
}

/// What an opening put in the Fila.
pub struct Opened {
    /// Where the first new track went in the Fila.
    pub first: Option<usize>,
    /// What was left out, in words (empty when nothing was).
    pub said: String,
    /// An opening asked for after this one is in the Fila already.
    pub late: bool,
    /// It was to play and does not, for it took too long.
    pub unplayed: bool,
}

impl Opener {
    /// Starts the reader. `cache` is where covers are copied to. `said` is told what a person
    /// should know about a file that turned out not to play.
    pub fn new(player: &Player, cache: &Path, said: impl Fn(String) + 'static) -> Self {
        Self::with_detail(player, cache, move |_, text, _| said(text))
    }

    /// The same, and `said` is also given the track and the technical sentence behind what it says, for
    /// whoever wants it.
    pub fn with_detail(player: &Player, cache: &Path, said: impl Fn(u64, String, String) + 'static) -> Self {
        Self::with_look(player, cache, said, failure::diagnose)
    }

    /// The same, and `look` is the second look at a file that does not play (it may be slow: GStreamer is
    /// given up to 8 seconds). It runs on a thread of its own, one file at a time, so that it never stands
    /// between a track that is asked for and its reading; the kind it finds reaches the Fila and the
    /// message when it ends.
    pub fn with_look(
        player: &Player,
        cache: &Path,
        said: impl Fn(u64, String, String) + 'static,
        look: impl Fn(&Path) -> failure::Failure + Send + 'static,
    ) -> Self {
        let jobs = Arc::new(Jobs::default());
        let (results, read) = channel::<Track>();
        let (to_look, looking) = channel::<Track>();
        let (looked, found) = channel::<(Track, failure::Failure)>();
        let cache = cache.to_owned();
        let work = jobs.clone();
        std::thread::Builder::new()
            .name("onda-reader".into())
            .spawn(move || {
                // the words of each file, shared by the tracks that are that file
                let mut words: HashMap<PathBuf, Weak<str>> = HashMap::new();
                while let Some(mut track) = work.next() {
                    probe::fill(&mut track, &cache);
                    if let Some(read) = &mut track.lyrics {
                        // a list may write the same file in many ways
                        let file = m3u::real(&track.path);
                        match words.get(&file).and_then(Weak::upgrade) {
                            Some(kept) if kept == *read => *read = kept,
                            _ => {
                                words.retain(|_, kept| kept.strong_count() > 0);
                                words.insert(file, Arc::downgrade(read));
                            }
                        }
                    }
                    let bad = track.problem.is_some().then(|| track.clone());
                    if results.send(track).is_err() {
                        break;
                    }
                    if let Some(bad) = bad {
                        let _ = to_look.send(bad);
                    }
                }
            })
            .expect("the reader thread starts");
        std::thread::Builder::new()
            .name("onda-look".into())
            .spawn(move || {
                while let Ok(track) = looking.recv() {
                    // why a song of a sheet does not play may be known already: its file has nothing wrong
                    let kind = track.failure.clone().unwrap_or_else(|| look(&track.path));
                    if looked.send((track, kind)).is_err() {
                        break;
                    }
                }
            })
            .expect("the look thread starts");
        // what the threads found is taken on the main loop, a few times a second
        let target = player.clone();
        glib::MainContext::ref_thread_default().spawn_local(async move {
            loop {
                glib::timeout_future(Duration::from_millis(100)).await;
                // taken before what was read: a file's failure is found after its reading, which would erase it
                let bad: Vec<_> = found.try_iter().collect();
                // all that was read by now goes in together: the window draws the Fila once a turn
                let mut done = Vec::new();
                loop {
                    match read.try_recv() {
                        Ok(read) => done.push(read),
                        Err(TryRecvError::Empty) => break,
                        // the reader has stopped: the Opener is gone
                        Err(TryRecvError::Disconnected) => return,
                    }
                }
                target.update_all(done.into_iter().map(|read| {
                    (read.id, move |track: &mut Track| {
                        let (id, path) = (track.id, track.path.clone());
                        *track = read;
                        track.id = id;
                        track.path = path;
                    })
                }));
                target.set_failures(bad.iter().map(|(track, kind)| (track.id, kind.clone())));
                for (track, kind) in bad {
                    let plain = kind.sentence();
                    if let Some(reason) = track.problem {
                        said(
                            track.id,
                            fill(gettext("Não toca: {}. {}"), &[&track.title, &plain]),
                            reason,
                        );
                    }
                }
            }
        });
        // a track the player must not start before it is read is read ahead of the others
        let ahead = jobs.clone();
        player.set_reader(move |track| ahead.first(track));
        let openings = Openings {
            player: player.clone(),
            jobs,
            waiting: RefCell::default(),
            asked: Cell::default(),
            played: Cell::default(),
            kept_comes: Cell::default(),
            after_the_kept: RefCell::default(),
        };
        let openings = Rc::new(openings);
        // the one that starts is told of with its words and its length, and so is the one after it, which another
        // order changes
        let ahead = Rc::downgrade(&openings);
        player.connect(move |event| {
            let Some(openings) = ahead.upgrade() else {
                return;
            };
            let another_next = match event {
                Event::Current(Some(_)) | Event::Playback => true,
                // one was added after the last, or the one that came next does not play
                Event::Queue => openings.player.state() != State::Stopped,
                _ => false,
            };
            if another_next {
                let near = openings.player.current_and_following();
                near.iter()
                    .rev()
                    .for_each(|track| openings.player.read_soon(track));
                openings
                    .jobs
                    .move_up(&near.iter().map(|track| track.id).collect::<Vec<_>>());
            }
        });
        Self { openings }
    }

    /// Puts back the Fila there was before another took its place (see [`Player::restore`]).
    pub fn restore(&self, before: Before) {
        let mut unread = before.tracks.clone();
        self.openings.player.restore(before);
        // what was read of its files while it was away was told to nobody
        let waiting: HashSet<u64> = self
            .openings
            .jobs
            .lock()
            .files
            .iter()
            .map(|track| track.id)
            .collect();
        unread.retain(|track| !track.read && !track.of_library && !waiting.contains(&track.id));
        unread
            .into_iter()
            .for_each(|track| self.openings.jobs.push(track));
    }

    /// The Fila of an earlier session is being read: what is opened waits for [`Opener::kept_came`].
    pub fn wait_for_the_kept(&self) {
        self.openings.kept_comes.set(true);
    }

    /// The Fila of an earlier session, when there is one, goes in, and what was opened meanwhile goes after it.
    /// Gives the numbers of its tracks, in their order.
    pub fn kept_came(&self, kept: Option<KeptFila>) -> Vec<u64> {
        let mut numbers = Vec::new();
        let player = &self.openings.player;
        if let Some(kept) = kept.filter(|kept| !kept.tracks.is_empty() && player.is_empty()) {
            player.bring_back(kept);
            let tracks = player.tracks();
            numbers.extend(tracks.iter().map(|track| track.id));
            tracks
                .into_iter()
                .filter(|track| !track.of_library && !track.read)
                .for_each(|track| self.openings.jobs.push(track));
        }
        self.openings.kept_comes.set(false);
        self.openings.deliver();
        for act in self.openings.after_the_kept.take() {
            act();
        }
        numbers
    }

    /// Does `act` to the Fila now, or once the one of an earlier session is in: done before, it would take its place.
    pub fn after_the_kept(&self, act: impl FnOnce() + 'static) {
        if self.openings.kept_comes.get() {
            self.openings.after_the_kept.borrow_mut().push(Box::new(act));
        } else {
            act();
        }
    }

    /// The files of the tracks `back`, by their numbers, are there again.
    pub fn came_back(&self, back: &HashSet<u64>) {
        let unknown = self.openings.player.take_marks_away(back);
        unknown
            .into_iter()
            .for_each(|track| self.openings.jobs.push(track));
    }

    /// Finds what is in `paths` and puts it at the end of the Fila; with `play`, the first of it starts playing,
    /// unless the person chose something else meanwhile or it took too long. `opened` is called when it is in the
    /// Fila, before it plays, and never when the Fila is emptied first. An opening goes to the Fila after the ones asked for
    /// before it, but does not wait long for one that does not answer: that one goes after it.
    // shortcut: a reading that never returns keeps its thread until the program ends; give it up when a person can say so
    pub fn open(&self, paths: &[PathBuf], play: bool, opened: impl FnOnce(Opened) + 'static) {
        let number = self.openings.asked.get() + 1;
        self.openings.asked.set(number);
        let asked = Instant::now();
        self.openings.waiting.borrow_mut().push(Opening {
            number,
            asked,
            commands: self.openings.player.commands(),
            play,
            late: false,
            found: None,
            opened: Box::new(opened),
        });
        let paths = paths.to_vec();
        let finding = gio::spawn_blocking(move || find(&paths));
        // the Opener may go while the files are read
        let openings = Rc::downgrade(&self.openings);
        glib::MainContext::ref_thread_default().spawn_local(async move {
            // a file that made the reading panic adds nothing
            let found = finding.await.unwrap_or_default();
            if let Some(openings) = openings.upgrade() {
                let mut waiting = openings.waiting.borrow_mut();
                if let Some(opening) = waiting.iter_mut().find(|opening| opening.number == number) {
                    opening.found = Some(found);
                }
                drop(waiting);
                openings.deliver();
            }
            // its turn comes by then, whatever happens to the ones before it
            let left = PATIENCE.saturating_sub(asked.elapsed());
            glib::timeout_future(left + Duration::from_millis(1)).await;
            if let Some(openings) = openings.upgrade() {
                openings.deliver();
            }
        });
    }

    /// Whether something that was opened is not in the Fila yet.
    pub fn is_opening(&self) -> bool {
        !self.openings.waiting.borrow().is_empty()
    }

    /// Whether something is still on its way to the Fila after [`SLOW`].
    pub fn is_slow(&self) -> bool {
        let cleared = self.openings.player.commands().cleared;
        self.openings
            .waiting
            .borrow()
            .iter()
            .any(|opening| opening.commands.cleared == cleared && opening.asked.elapsed() >= SLOW)
    }
}

/// The tracks of what is in `paths`, and what was left out, in words. It may never return.
fn find(paths: &[PathBuf]) -> (Vec<Track>, String) {
    let (paths, mut left_out, cut_sheet) = m3u::expand(paths);
    let found = scan::scan(&paths);
    left_out.extend(found.left_out.iter().cloned());
    // a sheet that was also opened by itself, or with its folder, is whole
    let cut_sheet =
        cut_sheet.filter(|(sheet, _)| found.files.iter().filter(|file| *file == sheet).count() == 1);
    let tracks = tracks_of(&found, cut_sheet, &mut left_out);
    (tracks, left_out_text(&left_out))
}

/// The tracks of what was found: a file is a track, and a cue sheet is a track for each of its songs.
/// A sheet found in a folder takes the place of the sound file it describes (the disc does not show
/// twice); a sheet that cannot be opened adds nothing and is told with what was left out. Of `cut_sheet` only
/// so many songs go in.
fn tracks_of(
    found: &scan::Scan,
    cut_sheet: Option<(PathBuf, usize)>,
    left_out: &mut Vec<(PathBuf, Why)>,
) -> Vec<Track> {
    let mut sheets: HashMap<&Path, Vec<Track>> = HashMap::new();
    let mut described: HashSet<PathBuf> = HashSet::new();
    for (at, path) in found
        .files
        .iter()
        .enumerate()
        .filter(|(_, path)| scan::is_cue(path))
    {
        match cue::open(path) {
            Ok(opened) => {
                if found.in_folders.contains(&at) {
                    described.extend(opened.files);
                }
                sheets.insert(path, opened.tracks);
            }
            Err(problem) => left_out.push((path.clone(), Why::Sheet(problem.sentence()))),
        }
    }
    if let Some((sheet, most)) = &cut_sheet
        && let Some(songs) = sheets.get_mut(sheet.as_path())
    {
        songs.truncate(*most);
    }
    let mut tracks = Vec::new();
    for (at, path) in found.files.iter().enumerate() {
        if scan::is_cue(path) {
            tracks.extend(sheets.get(path.as_path()).cloned().unwrap_or_default());
        } else if !(found.in_folders.contains(&at) && described.contains(path)) {
            tracks.push(Track::from_path(path));
        }
    }
    tracks
}

/// What was left out, said plainly: the lists that were not read to their end, then how many files, and the
/// first few by name and why.
pub fn left_out_text(left_out: &[(PathBuf, Why)]) -> String {
    let name = |path: &Path| {
        path.file_name()
            // a line of a list may be anything: no longer than a name can be
            .map(|n| n.to_string_lossy().chars().take(255).collect::<String>())
            .unwrap_or_default()
    };
    let (cut, left_out): (Vec<_>, Vec<_>) = left_out
        .iter()
        .partition(|(_, why)| matches!(why, Why::ListCut(_)));
    let most = m3u::MAX_NAMED.to_string();
    // the reason, when it is the number of songs; else (a huge text, or many lines that are no song) only the fact
    let songs = cut.iter().all(|(_, why)| *why == Why::ListCut(true));
    let mut text = match (cut.as_slice(), songs) {
        ([], _) => String::new(),
        ([(list, _)], true) => fill(
            gettext("A lista {} não foi lida até o fim: o Onda lê até {} músicas de listas por vez."),
            &[&name(list), &most],
        ),
        ([(list, _)], false) => fill(gettext("A lista {} não foi lida até o fim."), &[&name(list)]),
        (lists, true) => fill(
            gettext("{} listas não foram lidas até o fim: o Onda lê até {} músicas de listas por vez."),
            &[&lists.len().to_string(), &most],
        ),
        (lists, false) => fill(
            gettext("{} listas não foram lidas até o fim."),
            &[&lists.len().to_string()],
        ),
    };
    if left_out.is_empty() {
        return text;
    }
    if !text.is_empty() {
        text += "\n";
    }
    let count = left_out.len().to_string();
    text += &fill(
        ngettext(
            "{} arquivo ficou de fora:",
            "{} arquivos ficaram de fora:",
            left_out.len() as u32,
        ),
        &[&count],
    );
    for (path, why) in left_out.iter().take(3) {
        let reason = match why {
            Why::NotSound => gettext("não é som"),
            Why::Missing => gettext("não existe"),
            Why::Unreadable(why) => fill(gettext("não foi possível ler ({})"), &[why]),
            Why::Sheet(sentence) => sentence.clone(),
            Why::Elsewhere => gettext("não está neste computador"),
            Why::ListCut(_) => continue,
            Why::EmptyList => gettext("não tem nenhuma música"),
        };
        text += &format!("\n{} ({reason})", name(path));
    }
    if left_out.len() > 3 {
        text += &fill(gettext("\ne mais {}."), &[&(left_out.len() - 3).to_string()]);
    }
    text
}
