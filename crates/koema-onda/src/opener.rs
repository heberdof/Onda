//! Opening: files and folders become tracks of the Fila at once, and a worker thread reads them one
//! by one (tags, length, cover, or why a file does not play) and hands what it found back to the main
//! loop. The person's files are only read.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{TryRecvError, channel},
    },
    time::Duration,
};

use crate::{
    failure,
    i18n::{fill, gettext, ngettext},
    player::Player,
    probe,
    scan::{self, Why},
    track::Track,
};

/// The files waiting to be read, in the order they will be, and whether the reader should stop.
#[derive(Default)]
struct Waiting {
    files: VecDeque<Track>,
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

    /// `track` is read before every other file that waits (one that was waiting moves up).
    fn first(&self, track: Track) {
        let mut waiting = self.lock();
        waiting.files.retain(|waiting| waiting.id != track.id);
        waiting.files.push_front(track);
        drop(waiting);
        self.wake.notify_one();
    }

    /// The next file to read; none when the reader is to stop.
    fn next(&self) -> Option<Track> {
        let mut waiting = self.lock();
        loop {
            if waiting.closed {
                return None;
            }
            if let Some(track) = waiting.files.pop_front() {
                return Some(track);
            }
            waiting = self
                .wake
                .wait(waiting)
                .expect("the reader's list is never held across a panic");
        }
    }
}

pub struct Opener {
    player: Player,
    jobs: Arc<Jobs>,
}

impl Drop for Opener {
    fn drop(&mut self) {
        self.jobs.lock().closed = true;
        self.jobs.wake.notify_one();
    }
}

/// What `open` did.
pub struct Opened {
    /// Where the first new track went in the Fila.
    pub first: Option<usize>,
    /// What was left out, in words (empty when nothing was).
    pub said: String,
}

impl Opener {
    /// Starts the reader. `cache` is where covers are copied to. `said` is told what a person
    /// should know about a file that turned out not to play.
    pub fn new(player: &Player, cache: &Path, said: impl Fn(String) + 'static) -> Self {
        Self::with_detail(player, cache, move |text, _| said(text))
    }

    /// The same, and `said` is also given the technical sentence behind what it says, for whoever
    /// wants it.
    pub fn with_detail(player: &Player, cache: &Path, said: impl Fn(String, String) + 'static) -> Self {
        Self::with_look(player, cache, said, failure::diagnose)
    }

    /// The same, and `look` is the second look at a file that does not play (it may be slow: GStreamer is
    /// given up to 8 seconds). It runs on a thread of its own, one file at a time, so that it never stands
    /// between a track that is asked for and its reading; the kind it finds reaches the Fila and the
    /// message when it ends.
    pub fn with_look(
        player: &Player,
        cache: &Path,
        said: impl Fn(String, String) + 'static,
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
                while let Some(mut track) = work.next() {
                    probe::fill(&mut track, &cache);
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
                    let kind = look(&track.path);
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
                loop {
                    let read = match read.try_recv() {
                        Ok(read) => read,
                        Err(TryRecvError::Empty) => break,
                        // the reader has stopped: the Opener is gone
                        Err(TryRecvError::Disconnected) => return,
                    };
                    target.update(read.id, |track| {
                        let (id, path) = (track.id, track.path.clone());
                        *track = read;
                        track.id = id;
                        track.path = path;
                    });
                }
                while let Ok((track, kind)) = found.try_recv() {
                    let plain = kind.sentence();
                    target.set_failure(track.id, kind);
                    if let Some(reason) = track.problem {
                        said(fill(gettext("Não toca: {}. {}"), &[&track.title, &plain]), reason);
                    }
                }
            }
        });
        // a track the player must not start before it is read is read ahead of the others
        let ahead = jobs.clone();
        player.set_reader(move |track| ahead.first(track));
        Self {
            player: player.clone(),
            jobs,
        }
    }

    /// Puts what is in `paths` at the end of the Fila and has it read.
    pub fn open(&self, paths: &[PathBuf]) -> Opened {
        let found = scan::scan(paths);
        let said = left_out_text(&found.left_out);
        let tracks: Vec<Track> = found.files.iter().map(|path| Track::from_path(path)).collect();
        let first = self.player.append(tracks);
        if let Some(first) = first {
            for track in self.player.tracks().into_iter().skip(first) {
                self.jobs.push(track);
            }
        }
        Opened { first, said }
    }
}

/// What was left out, said plainly: how many, and the first few by name and why.
pub fn left_out_text(left_out: &[(PathBuf, Why)]) -> String {
    if left_out.is_empty() {
        return String::new();
    }
    let name = |path: &Path| {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let count = left_out.len().to_string();
    let mut text = fill(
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
        };
        text += &format!("\n{} ({reason})", name(path));
    }
    if left_out.len() > 3 {
        text += &fill(gettext("\ne mais {}."), &[&(left_out.len() - 3).to_string()]);
    }
    text
}
