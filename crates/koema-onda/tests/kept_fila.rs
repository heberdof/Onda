//! The Fila from one session to the next: each session here is a player, an opener and a keeper of their own on the
//! same data folder. The sound goes to a sink of the test, and no real device is reached.

mod common;

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use common::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use koema_onda::{
    failure::{self, Failure},
    keeper::Keeper,
    library::{KeptFila, Library, Problem},
    opener::Opener,
    player::{Player, Repeat, State},
    track::Track,
};

const SECOND: u64 = 1_000_000_000;

struct Session {
    context: glib::MainContext,
    player: Player,
    opener: Rc<Opener>,
    keeper: Keeper,
    capture: Capture,
}

impl Session {
    /// Onda opens; what it kept is on its way.
    fn begin(home: &Path) -> Self {
        Self::begin_with(home, |_| {})
    }

    fn begin_with(home: &Path, before: impl FnOnce(&Player)) -> Self {
        let context = glib::MainContext::ref_thread_default();
        let (sink, capture) = sink();
        let player = Player::new(sink).unwrap();
        before(&player);
        let opener = Rc::new(Opener::new(&player, &home.join("covers"), |_| {}));
        let keeper = Keeper::start(home, &player, &opener);
        Self {
            context,
            player,
            opener,
            keeper,
            capture,
        }
    }

    fn back(home: &Path) -> Self {
        let session = Self::begin(home);
        session.wait("the Fila is back", |s| !s.player.is_empty());
        session
    }

    fn wait(&self, what: &str, done: impl Fn(&Self) -> bool) {
        wait(&self.context, 20, what, || done(self));
    }

    /// The titles of the Fila, in its order.
    fn titles(&self) -> Vec<String> {
        self.player
            .tracks()
            .into_iter()
            .map(|track| track.title)
            .collect()
    }

    /// Onda is closed, as its window does it.
    fn close(self) {
        self.keeper.close();
        self.player.stop();
    }

    /// Onda dies: nothing is said to the keeper.
    fn die(self) {
        let _ = self.player.playbin().set_state(gst::State::Null);
    }
}

/// Each level that sounded, and for how many frames.
fn levels(capture: &Capture) -> Vec<(i16, usize)> {
    let left = capture.left();
    left.chunk_by(|a, b| a == b)
        .map(|same| (same[0], same.len()))
        .collect()
}

/// Runs `test` on a main loop of its own.
fn on_a_loop(test: impl FnOnce(&Path)) {
    setup();
    let home = temp();
    glib::MainContext::new()
        .with_thread_default(|| test(home.path()))
        .unwrap();
}

/// Two seconds at the level 1000 and two at 2000: what sounds says where the song is.
fn two_levels(home: &Path, name: &str) -> PathBuf {
    let path = home.join(name);
    let half = 2 * RATE as usize;
    write_wav(&path, RATE as u32, &[vec![1000; half], vec![2000; half]].concat());
    path
}

fn level(home: &Path, name: &str, level: i16) -> PathBuf {
    let path = home.join(name);
    write_wav(&path, RATE as u32, &vec![level; 3 * RATE as usize]);
    path
}

/// What is kept now, read as another program would.
fn kept(home: &Path) -> KeptFila {
    Library::open(home).unwrap().fila().unwrap()
}

/// Keeps `paths` as a session before this one, at `position` of the track `current`.
fn keep(home: &Path, paths: &[PathBuf], current: usize, position: u64) {
    let tracks = paths.iter().map(|path| Track {
        of_library: true,
        ..Track::from_path(path)
    });
    let fila = KeptFila {
        tracks: tracks.collect(),
        order: Vec::new(),
        current: Some(current),
        position,
    };
    Library::open(home).unwrap().keep_fila(&fila, 1).unwrap();
}

#[test]
fn the_fila_comes_back_silent_and_goes_on_from_where_it_was() {
    on_a_loop(|home| {
        let songs = [
            level(home, "a.wav", -500),
            two_levels(home, "b.wav"),
            level(home, "c.wav", -700),
        ];
        let first = Session::begin(home);
        open(&first.opener, &songs);
        first.player.play_index(1);
        first.wait("it plays", |s| s.capture.frames() > 1000);
        first.player.seek(5 * SECOND / 2);
        first.wait("the second half", |s| s.capture.left().contains(&2000));
        first.close();

        let second = Session::back(home);
        assert_eq!(second.titles(), ["a", "b", "c"]);
        assert_eq!(second.player.current(), Some(1));
        assert_eq!(second.player.state(), State::Paused);
        let place = second.player.position().unwrap();
        assert!((5 * SECOND / 2..4 * SECOND).contains(&place), "{place}");
        pump(&second.context, 1500);
        assert_eq!(second.capture.frames(), 0, "nothing sounds by itself");
        assert_eq!(second.player.position(), Some(place));

        second.player.play();
        // what the pipeline had ready before it moved to the place is thrown away, and never sounded
        second.wait("it goes on", |s| s.capture.left().contains(&2000));
        let heard = levels(&second.capture);
        assert!(
            matches!(heard[..], [(2000, _)]),
            "from where it was, not from the beginning: {heard:?}"
        );
        second.close();
    });
}

#[test]
fn closed_at_once_the_fila_that_was_kept_stays() {
    on_a_loop(|home| {
        keep(
            home,
            &[level(home, "a.wav", 1), level(home, "b.wav", 2)],
            1,
            SECOND,
        );
        let before = kept(home);
        // before it was read, and after
        Session::begin(home).close();
        assert_eq!(kept(home), before);
        for _ in 0..2 {
            Session::back(home).close();
            let now = kept(home);
            assert_eq!((now.current, now.position), (Some(1), SECOND));
            assert_eq!(now.tracks.len(), 2);
        }
    });
}

#[test]
fn closed_at_any_moment_of_the_opening_the_fila_that_was_kept_stays() {
    on_a_loop(|home| {
        keep(
            home,
            &[level(home, "a.wav", 1), level(home, "b.wav", 2)],
            1,
            SECOND,
        );
        // a turn of the main loop more each time, until the Fila is back well before the closing
        let mut back = 0;
        for turns in 0.. {
            let session = Session::begin(home);
            for _ in 0..turns {
                session.context.iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
            back += u32::from(!session.player.is_empty());
            session.close();
            let now = kept(home);
            assert_eq!(
                (now.tracks.len(), now.current, now.position),
                (2, Some(1), SECOND),
                "closed after {turns} turns"
            );
            if back == 5 {
                break;
            }
        }
    });
}

/// Onda may die, or the computer lose its power, right after the first thing it writes: the database takes no other.
#[test]
fn what_is_first_written_of_the_fila_that_comes_back_has_its_place() {
    on_a_loop(|home| {
        keep(
            home,
            &[level(home, "a.wav", 1), level(home, "b.wav", 2)],
            1,
            SECOND,
        );
        let db = rusqlite::Connection::open(home.join("onda/library.db")).unwrap();
        let before: i64 = db
            .query_row("SELECT list FROM fila_now", [], |row| row.get(0))
            .unwrap();
        db.execute_batch(
            "CREATE TRIGGER no_other BEFORE UPDATE ON fila_now BEGIN SELECT RAISE(ABORT, 'Onda is dead'); END",
        )
        .unwrap();
        let session = Session::back(home);
        session.wait("it is written", |_| {
            db.query_row("SELECT list FROM fila_now", [], |row| row.get::<_, i64>(0))
                .unwrap()
                != before
        });
        session.die();
        let now = kept(home);
        assert_eq!(
            (now.tracks.len(), now.current, now.position),
            (2, Some(1), SECOND)
        );
    });
}

#[test]
fn a_file_opened_with_onda_goes_after_the_fila_that_comes_back_and_plays() {
    on_a_loop(|home| {
        keep(
            home,
            &[level(home, "a.wav", 100), level(home, "b.wav", 200)],
            0,
            SECOND,
        );
        let new = level(home, "new.wav", 300);
        // the library is slow to open: the file is found long before
        let lock = std::fs::File::open(home.join("onda/library.lock")).unwrap();
        lock.lock().unwrap();
        let session = Session::begin(home);
        session.opener.open(&[new], true, |_| {});
        pump(&session.context, 1000);
        assert!(session.player.is_empty(), "it waits for the Fila");
        drop(lock);
        session.wait("the file plays", |s| s.capture.frames() > 1000);
        assert_eq!(session.titles(), ["a", "b", "new"]);
        assert_eq!(session.player.current(), Some(2));
        assert!(session.capture.left().iter().all(|&s| s == 300));
        session.close();
    });
}

#[test]
fn a_library_busy_for_longer_than_onda_asks_for_it_keeps_the_fila_it_had() {
    on_a_loop(|home| {
        keep(
            home,
            &[level(home, "a.wav", 100), level(home, "b.wav", 200)],
            1,
            SECOND,
        );
        let before = kept(home);
        let other = rusqlite::Connection::open(home.join("onda/library.db")).unwrap();
        other.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let session = Session::begin(home);
        session.opener.open(&[level(home, "new.wav", 300)], true, |_| {});
        let asked = Instant::now();
        wait(&session.context, 60, "the file plays", || {
            session.capture.frames() > 1000
        });
        println!("it plays after {:?}", asked.elapsed());
        other.execute_batch("ROLLBACK").unwrap();
        // the library is free again, and every occasion to write goes by
        session.keeper.tick(Instant::now() + Duration::from_secs(11));
        session.player.pause();
        pump(&session.context, 500);
        assert_eq!(session.titles(), ["new"]);
        assert_eq!(kept(home), before, "while it is open");
        session.close();
        assert_eq!(kept(home), before, "after it is closed");
    });
}

#[test]
fn a_file_opened_with_nothing_kept_plays() {
    on_a_loop(|home| {
        let session = Session::begin(home);
        session.opener.open(&[level(home, "new.wav", 300)], true, |_| {});
        session.wait("the file plays", |s| s.capture.frames() > 1000);
        session.close();
    });
}

#[test]
fn while_it_plays_the_place_is_written_every_ten_seconds_and_no_sooner() {
    on_a_loop(|home| {
        let session = Session::begin(home);
        let begun = Instant::now();
        open(&session.opener, &[two_levels(home, "a.wav")]);
        session.player.play_index(0);
        session.wait("a second passes", |s| s.player.position() > Some(SECOND));
        session.keeper.tick(begun + Duration::from_secs(9));
        pump(&session.context, 300);
        let early = kept(home);
        assert_eq!(early.tracks.len(), 1);
        assert!(early.position < SECOND, "not every second: {}", early.position);
        session.keeper.tick(begun + Duration::from_secs(12));
        wait(&session.context, 5, "the place is written", || {
            kept(home).position > SECOND
        });
        // it dies: what was written is what comes back
        session.die();
        let next = Session::back(home);
        assert!(next.player.position() > Some(SECOND));
        next.close();
    });
}

#[test]
fn a_pause_a_jump_and_another_song_are_written_without_closing() {
    on_a_loop(|home| {
        let session = Session::begin(home);
        open(
            &session.opener,
            &[level(home, "a.wav", 1), level(home, "b.wav", 2)],
        );
        session.player.play_index(1);
        wait(&session.context, 5, "the song is written", || {
            kept(home).current == Some(1)
        });
        session.wait("it plays", |s| s.player.position() > Some(SECOND / 5));
        session.player.pause();
        wait(&session.context, 5, "the pause is written", || {
            kept(home).position > SECOND / 5
        });
        session.player.seek(2 * SECOND);
        session.keeper.tick(Instant::now() + Duration::from_secs(20));
        wait(&session.context, 5, "the jump is written", || {
            kept(home).position == 2 * SECOND
        });
        session.close();
    });
}

#[test]
fn a_song_whose_file_is_gone_is_marked_and_skipped() {
    on_a_loop(|home| {
        let songs = [
            level(home, "a.wav", 100),
            home.join("gone.wav"),
            level(home, "c.wav", 300),
        ];
        keep(home, &songs, 0, 0);
        let session = Session::back(home);
        session.wait("the mark", |s| s.player.tracks()[1].problem.is_some());
        let tracks = session.player.tracks();
        assert_eq!(tracks[1].failure, Some(Failure::Missing));
        assert!(tracks[0].problem.is_none() && tracks[2].problem.is_none());
        assert_eq!(session.player.state(), State::Paused, "the rest did not stop");
        session.player.next();
        session.wait("the one after it plays", |s| s.capture.frames() > 1000);
        assert_eq!(session.player.current(), Some(2));
        session.close();
        assert_eq!(kept(home).tracks.len(), 3, "and it stays in the Fila");
    });
}

#[test]
fn the_song_that_was_playing_and_is_gone_stays_the_current_one_and_play_goes_to_the_next() {
    on_a_loop(|home| {
        let songs = [
            level(home, "a.wav", 100),
            home.join("gone.wav"),
            home.join("gone too.wav"),
            two_levels(home, "d.wav"),
        ];
        keep(home, &songs, 1, SECOND);
        for _ in 0..2 {
            let session = Session::back(home);
            session.wait("the mark", |s| s.player.tracks()[1].problem.is_some());
            pump(&session.context, 500);
            assert_eq!(session.player.current(), Some(1));
            assert_eq!(session.player.state(), State::Paused);
            assert_eq!(session.capture.frames(), 0);
            session.close();
            // its place waits for the disk to come back, for as long as the person does not play
            assert_eq!((kept(home).current, kept(home).position), (Some(1), SECOND));
        }
        let session = Session::begin(home);
        let failed = Rc::new(std::cell::Cell::new(false));
        let tell = failed.clone();
        session.player.connect(move |event| {
            if matches!(event, koema_onda::player::Event::Failed(..)) {
                tell.set(true);
            }
        });
        session.wait("the mark", |s| {
            s.player
                .tracks()
                .get(1)
                .is_some_and(|track| track.problem.is_some())
        });
        session.player.play();
        session.wait("the next that exists plays", |s| s.capture.frames() > 1000);
        assert_eq!(session.player.current(), Some(3));
        let heard = levels(&session.capture);
        assert!(matches!(heard[..], [(1000, _)]), "from its beginning: {heard:?}");
        assert!(!failed.get(), "the one that is gone was not tried");
        session.close();
    });
}

#[test]
fn the_mark_leaves_by_itself_when_the_disk_is_plugged_in() {
    on_a_loop(|home| {
        let (disk, away) = (home.join("disk"), home.join("away"));
        std::fs::create_dir(&disk).unwrap();
        let songs = [
            level(home, "a.wav", 100),
            two_levels(&disk, "b.wav"),
            level(&disk, "c.wav", 300),
            home.join("never there.wav"),
            home.join("bad.wav"),
        ];
        std::fs::write(&songs[4], "no sound at all").unwrap();
        keep(home, &songs, 1, 5 * SECOND / 2);
        // one that no session has read yet
        let mut fila = kept(home);
        fila.tracks[2].of_library = false;
        fila.tracks[4].of_library = false;
        Library::open(home).unwrap().keep_fila(&fila, 1).unwrap();
        std::fs::rename(&disk, &away).unwrap();
        let session = Session::back(home);
        let marks = |s: &Session| -> Vec<bool> {
            s.player
                .tracks()
                .iter()
                .map(|track| track.problem.is_some())
                .collect()
        };
        session.wait("the marks", |s| marks(s) == [false, true, true, true, true]);
        let lost = Rc::new(std::cell::Cell::new(false));
        let (tell, player) = (lost.clone(), session.player.clone());
        session.player.connect(move |_| {
            if player.tracks()[4].problem.is_none() {
                tell.set(true);
            }
        });
        pump(&session.context, 4000);
        assert_eq!(marks(&session), [false, true, true, true, true], "nothing came");
        std::fs::rename(&away, &disk).unwrap();
        session.wait("the marks go", |s| marks(s) == [false, false, false, true, true]);
        assert_eq!(session.player.tracks()[1].failure, None);
        session.wait("the one that was never read is read", |s| {
            s.player.tracks()[2].duration.is_some()
        });
        pump(&session.context, 3500);
        assert!(
            !lost.get(),
            "a file that is there and does not play keeps its mark"
        );
        assert_eq!(session.player.state(), State::Paused);
        assert_eq!(session.capture.frames(), 0, "in silence");
        // the one that was playing goes on where it was
        session.player.play();
        session.wait("it plays", |s| s.capture.left().contains(&2000));
        assert_eq!(session.player.current(), Some(1));
        assert!(matches!(levels(&session.capture)[..], [(2000, _)]));
        session.close();
    });
}

#[test]
fn a_disk_that_goes_and_comes_with_onda_open_takes_its_mark_away_too() {
    on_a_loop(|home| {
        let (disk, away) = (home.join("disk"), home.join("away"));
        std::fs::create_dir(&disk).unwrap();
        let song = level(&disk, "b.wav", 200);
        let session = Session::begin(home);
        open(&session.opener, &[level(home, "a.wav", 100), song]);
        session.wait("they were read", |s| {
            s.player.tracks().iter().all(|track| track.read)
        });
        std::fs::rename(&disk, &away).unwrap();
        session.player.play_index(1);
        session.wait("the mark", |s| s.player.tracks()[1].problem.is_some());
        pump(&session.context, 4000);
        assert!(session.player.tracks()[1].problem.is_some());
        std::fs::rename(&away, &disk).unwrap();
        session.wait("the mark goes", |s| s.player.tracks()[1].problem.is_none());
        session.close();
    });
}

#[test]
fn a_file_that_is_back_before_the_first_look_loses_its_mark_too() {
    on_a_loop(|home| {
        let (song, away) = (level(home, "b.wav", 200), home.join("away"));
        let session = Session::begin(home);
        open(&session.opener, &[level(home, "a.wav", 100), song.clone()]);
        session.wait("they were read", |s| {
            s.player.tracks().iter().all(|track| track.read)
        });
        std::fs::rename(&song, &away).unwrap();
        session.player.play_index(1);
        session.wait("the mark", |s| s.player.tracks()[1].problem.is_some());
        // the reason, as the window asks for it
        assert_eq!(failure::at_playback(&song), Failure::Missing);
        session
            .player
            .set_failure(session.player.tracks()[1].id, Failure::Missing);
        std::fs::rename(&away, &song).unwrap();
        session.wait("the mark goes", |s| s.player.tracks()[1].problem.is_none());
        session.close();
    });
}

#[test]
fn with_no_song_after_the_one_that_is_gone_play_goes_to_the_first() {
    on_a_loop(|home| {
        keep(
            home,
            &[level(home, "a.wav", 100), home.join("gone.wav")],
            1,
            SECOND,
        );
        let session = Session::back(home);
        session.wait("the mark", |s| s.player.tracks()[1].problem.is_some());
        session.player.play();
        session.wait("the first plays", |s| s.capture.frames() > 1000);
        assert_eq!(session.player.current(), Some(0));
        session.close();
        keep(home, &[home.join("gone.wav")], 0, 0);
        let session = Session::back(home);
        session.wait("the mark", |s| s.player.tracks()[0].problem.is_some());
        session.player.play();
        pump(&session.context, 500);
        assert_eq!(
            session.player.state(),
            State::Paused,
            "with none to play, nothing changes"
        );
        session.close();
    });
}

#[test]
fn an_emptied_fila_is_empty_the_next_time() {
    on_a_loop(|home| {
        keep(home, &[level(home, "a.wav", 1)], 0, SECOND);
        let session = Session::back(home);
        session.player.clear();
        wait(&session.context, 5, "it is written without closing", || {
            kept(home).tracks.is_empty()
        });
        session.close();
        let next = Session::begin(home);
        pump(&next.context, 700);
        assert!(next.player.is_empty());
        assert_eq!(next.player.state(), State::Stopped);
        next.close();
    });
}

#[test]
fn the_drawn_order_comes_back_and_a_wrong_one_is_drawn_again() {
    on_a_loop(|home| {
        let songs: Vec<_> = (0..12).map(|n| level(home, &format!("{n:02}.wav"), n)).collect();
        let shuffled = |home: &Path| {
            let session = Session::begin_with(home, |player| player.set_shuffle(true));
            session.wait("the Fila is back", |s| !s.player.is_empty());
            session
        };
        keep(home, &songs, 4, 0);
        // the library knows no order: one is drawn
        let session = shuffled(home);
        let order = session.player.to_keep().order;
        assert_eq!(order.len(), 12);
        session.close();
        let session = shuffled(home);
        assert_eq!(session.player.to_keep().order, order);
        session.close();

        let mut wrong = kept(home);
        wrong.order = vec![3, 1];
        wrong.current = Some(99);
        Library::open(home).unwrap().keep_fila(&wrong, 1).unwrap();
        let session = shuffled(home);
        let mut again = session.player.to_keep().order;
        again.sort_unstable();
        assert!(again.into_iter().eq(0..12), "every song once");
        assert_eq!(session.player.current(), Some(0), "no song was the hundredth");
        session.close();
    });
}

#[test]
fn songs_of_a_cue_sheet_come_back_as_their_stretches() {
    on_a_loop(|home| {
        let sound = two_levels(home, "disc.wav");
        let sheet = home.join("disc.cue");
        let text = "FILE \"disc.wav\" WAVE\r\n  TRACK 01 AUDIO\r\n    TITLE \"One\"\r\n    INDEX 01 00:00:00\r\n  \
                    TRACK 02 AUDIO\r\n    TITLE \"Two\"\r\n    INDEX 01 00:02:00\r\n";
        std::fs::write(&sheet, text).unwrap();
        let first = Session::begin(home);
        open(&first.opener, &[sheet]);
        let before: Vec<_> = first
            .player
            .tracks()
            .iter()
            .map(|t| (t.path.clone(), t.cue))
            .collect();
        assert_eq!(before.len(), 2);
        assert_eq!(before[0].0, sound);
        first.player.play_index(1);
        first.wait("it plays", |s| s.player.position() > Some(SECOND / 2));
        first.close();
        let second = Session::back(home);
        let after: Vec<_> = second
            .player
            .tracks()
            .iter()
            .map(|t| (t.path.clone(), t.cue))
            .collect();
        assert_eq!(after, before);
        assert_eq!(second.titles(), ["One", "Two"]);
        second.player.play();
        // what the pipeline had ready before it moved to the place is thrown away, and never sounded
        second.wait("it goes on", |s| s.capture.left().contains(&2000));
        let heard = levels(&second.capture);
        assert!(
            matches!(heard[..], [(2000, _)]),
            "the second song's sound: {heard:?}"
        );
        assert!(second.player.position() > Some(SECOND / 2));
        second.close();
    });
}

#[test]
fn a_video_comes_back_at_its_beginning_and_its_reading_starts_nothing() {
    on_a_loop(|home| {
        let film = home.join("film.webm");
        let format = VIDEO_FORMATS[1];
        make_video(&film, format, 3.0, true);
        keep(home, &[film], 0, SECOND);
        // not read by the session before: it is read now
        let mut fila = kept(home);
        fila.tracks[0].of_library = false;
        fila.position = 0;
        Library::open(home).unwrap().keep_fila(&fila, 1).unwrap();
        let session = Session::back(home);
        session.wait("it was read", |s| s.player.tracks()[0].read);
        pump(&session.context, 700);
        assert_eq!(session.player.state(), State::Paused);
        assert_eq!(session.capture.frames(), 0);
        assert!(!session.player.pipeline_has_picture());
        session.player.play();
        session.wait("it plays when asked", |s| s.player.position() > Some(SECOND));
        session.close();
        assert_eq!(kept(home).position, 0);
    });
}

#[test]
fn a_damaged_library_is_left_for_who_tells_the_person_and_the_next_fila_is_kept() {
    on_a_loop(|home| {
        std::fs::create_dir_all(home.join("onda")).unwrap();
        std::fs::write(home.join("onda/library.db"), vec![b'x'; 9000]).unwrap();
        let session = Session::begin(home);
        pump(&session.context, 700);
        assert!(
            matches!(Library::open(home), Err(Problem::Damaged(_))),
            "still there to be told of"
        );
        open(&session.opener, &[level(home, "a.wav", 1)]);
        session.close();
        assert_eq!(kept(home).tracks.len(), 1);
    });
}

#[test]
fn a_library_set_aside_while_onda_is_open_does_not_take_the_fila_with_it() {
    on_a_loop(|home| {
        let session = Session::begin(home);
        open(&session.opener, &[level(home, "a.wav", 1)]);
        wait(&session.context, 5, "it is written", || {
            kept(home).tracks.len() == 1
        });
        std::fs::rename(home.join("onda/library.db"), home.join("onda/aside.db")).unwrap();
        // the last writing is the only one there is after it
        session.close();
        assert_eq!(kept(home).tracks.len(), 1);
    });
}

#[test]
fn a_library_of_a_newer_onda_is_not_written_and_the_fila_still_works() {
    on_a_loop(|home| {
        keep(home, &[level(home, "a.wav", 1)], 0, SECOND);
        let file = home.join("onda/library.db");
        let db = rusqlite::Connection::open(&file).unwrap();
        // a form this Onda does not know, with more in it than it would write
        db.execute_batch(
            "ALTER TABLE fila ADD COLUMN stars INTEGER; UPDATE fila SET stars = 5; PRAGMA user_version = 99;",
        )
        .unwrap();
        drop(db);
        let before = std::fs::read(&file).unwrap();
        let session = Session::begin(home);
        pump(&session.context, 500);
        assert!(
            session.player.is_empty(),
            "the kept one is not this Onda's to read"
        );
        session.opener.open(&[level(home, "b.wav", 2)], true, |_| {});
        session.wait("it plays", |s| s.capture.frames() > 1000);
        assert_eq!(session.titles(), ["b"]);
        session.player.pause();
        session.keeper.tick(Instant::now() + Duration::from_secs(20));
        session.close();
        assert!(
            std::fs::read(&file).unwrap() == before,
            "byte for byte what it was"
        );
        let db = rusqlite::Connection::open(&file).unwrap();
        let there: (String, i64, i64) = db
            .query_row("SELECT title, stars, position FROM fila, fila_now", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        assert_eq!(there, ("a".to_owned(), 5, SECOND as i64), "for the newer Onda");
    });
}

#[test]
fn the_last_of_two_ondas_to_write_keeps_its_own_fila_whole() {
    on_a_loop(|home| {
        let one = Session::begin(home);
        open(&one.opener, &[level(home, "a.wav", 1), level(home, "b.wav", 2)]);
        one.player.set_repeat(Repeat::Queue);
        one.player.play_index(1);
        wait(&one.context, 5, "it is written", || kept(home).current == Some(1));
        keep(home, &[level(home, "other.wav", 3)], 0, 0);
        // the place alone is not mixed into the Fila of the other
        one.player.pause();
        pump(&one.context, 300);
        assert_eq!((kept(home).tracks.len(), kept(home).current), (1, Some(0)));
        one.keeper.tick(Instant::now() + Duration::from_secs(20));
        wait(&one.context, 5, "the whole Fila is written", || {
            kept(home).tracks.len() == 2
        });
        assert_eq!(kept(home).current, Some(1));
        one.close();
    });
}
