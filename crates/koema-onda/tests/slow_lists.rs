//! Opening what takes long to answer, or never does: a list whose reading stands still, as one on a network folder
//! that stopped. The order in the Fila, what plays, and that nothing waits for it. No sound, no real device, no
//! session bus, no screen (see `common`).

mod common;

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use common::*;
use koema_onda::{
    opener::{Opened, Opener},
    player::{Player, State},
};

struct Rig {
    context: glib::MainContext,
    dir: tempfile::TempDir,
    player: Player,
    opener: Option<Opener>,
    /// What each opening said when it went to the Fila.
    told: Rc<RefCell<Vec<Opened>>>,
}

fn rig(body: impl FnOnce(&mut Rig)) {
    setup();
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let player = Player::new(sink().0).unwrap();
            let dir = temp();
            let opener = Some(Opener::new(&player, &dir.path().join("cache"), |_| {}));
            body(&mut Rig {
                context: context.clone(),
                dir,
                player,
                opener,
                told: Rc::default(),
            });
        })
        .unwrap();
}

impl Rig {
    /// A list of one song of its name.
    fn list(&self, name: &str) -> PathBuf {
        write_wav(
            &path_in(&self.dir, &format!("{name}.wav")),
            8000,
            &vec![300; 8000 * 60],
        );
        let list = path_in(&self.dir, &format!("{name}.m3u"));
        std::fs::write(&list, format!("{name}.wav\n")).unwrap();
        list
    }

    /// Asks for `path`, as the window does: it plays when it comes.
    fn open(&self, path: &std::path::Path) {
        let told = self.told.clone();
        let asked = Instant::now();
        let opener = self.opener.as_ref().unwrap();
        opener.open(&[path.to_owned()], true, move |opened| {
            told.borrow_mut().push(opened)
        });
        let took = asked.elapsed();
        assert!(
            took < Duration::from_secs(1),
            "whoever opens waits {took:?} for the list"
        );
    }

    fn titles(&self) -> Vec<String> {
        self.player
            .tracks()
            .into_iter()
            .map(|track| track.title)
            .collect()
    }

    fn opened(&self, seconds: u64) {
        wait(
            &self.context,
            seconds,
            "all that was asked for is in the Fila",
            || !self.opener.as_ref().unwrap().is_opening(),
        );
    }

    fn assert_plays(&self, title: &str) {
        assert_eq!(self.player.current_track().unwrap().title, title);
        assert_eq!(self.player.state(), State::Playing);
    }

    /// Waits until the reading of `list` stands still.
    fn stands_still(&self, held: &Held) {
        wait(&self.context, 5, "the list is being read", || {
            held.is_waited_for()
        });
    }
}

#[test]
fn a_list_that_answers_late_goes_before_the_list_asked_for_after_it_and_the_last_one_plays() {
    rig(|rig| {
        let (slow, quick) = (rig.list("lenta"), rig.list("rápida"));
        let held = Held::new(&slow);
        rig.open(&slow);
        rig.stands_still(&held);
        rig.open(&quick);
        pump(&rig.context, 700);
        assert_eq!(rig.titles(), [""; 0], "the second waits for the first");
        drop(held);
        rig.opened(5);
        assert_eq!(rig.titles(), ["lenta", "rápida"]);
        rig.assert_plays("rápida");
        assert!(rig.told.borrow().iter().all(|opened| !opened.late));
    });
}

#[test]
fn a_list_that_answers_late_goes_before_the_file_asked_for_after_it() {
    rig(|rig| {
        let slow = rig.list("lenta");
        rig.list("só");
        let held = Held::new(&slow);
        rig.open(&slow);
        rig.stands_still(&held);
        rig.open(&path_in(&rig.dir, "só.wav"));
        pump(&rig.context, 700);
        assert_eq!(rig.titles(), [""; 0], "the file waits for the list");
        drop(held);
        rig.opened(5);
        assert_eq!(rig.titles(), ["lenta", "só"]);
        rig.assert_plays("só");
    });
}

#[test]
fn a_list_that_does_not_answer_does_not_stop_what_is_asked_for_after_it() {
    rig(|rig| {
        let stuck = rig.list("parada");
        let (second, third) = (rig.list("segunda"), rig.list("terceira"));
        let held = Held::new(&stuck);
        rig.open(&stuck);
        rig.stands_still(&held);
        rig.open(&second);
        wait(&rig.context, 5, "the second does not wait for ever", || {
            rig.titles() == ["segunda"]
        });
        rig.assert_plays("segunda");
        // the wait was made once
        rig.open(&third);
        wait(&rig.context, 1, "the third does not wait", || {
            rig.titles().len() == 2
        });
        rig.assert_plays("terceira");
        assert!(rig.opener.as_ref().unwrap().is_opening());
        // it answers at last: after the others, and the sound goes on where it is
        drop(held);
        rig.opened(5);
        assert_eq!(rig.titles(), ["segunda", "terceira", "parada"]);
        rig.assert_plays("terceira");
        let late: Vec<bool> = rig.told.borrow().iter().map(|opened| opened.late).collect();
        assert_eq!(late, [false, false, true]);
    });
}

#[test]
fn a_list_asked_for_again_while_it_is_read_goes_twice() {
    rig(|rig| {
        let slow = rig.list("lenta");
        let held = Held::new(&slow);
        rig.open(&slow);
        rig.stands_still(&held);
        rig.open(&slow);
        pump(&rig.context, 300);
        drop(held);
        rig.opened(5);
        assert_eq!(rig.titles(), ["lenta", "lenta"]);
        assert_eq!(rig.player.current(), Some(1));
        assert_eq!(rig.player.state(), State::Playing);
    });
}

#[test]
fn a_list_being_read_when_the_fila_is_emptied_does_not_come_back() {
    rig(|rig| {
        rig.open(&rig.list("antes"));
        rig.opened(5);
        let slow = rig.list("lenta");
        let held = Held::new(&slow);
        rig.open(&slow);
        rig.stands_still(&held);
        rig.player.clear();
        // and what is asked for after it does not wait for it
        rig.open(&rig.list("depois"));
        wait(&rig.context, 1, "the next opening", || rig.titles() == ["depois"]);
        drop(held);
        pump(&rig.context, 700);
        assert_eq!(rig.titles(), ["depois"]);
        rig.assert_plays("depois");
    });
}

#[test]
fn a_list_that_answers_late_does_not_take_the_sound_from_what_the_person_chose_meanwhile() {
    rig(|rig| {
        rig.open(&rig.list("uma"));
        rig.open(&rig.list("outra"));
        rig.opened(5);
        let (slow, slower) = (rig.list("lenta"), rig.list("mais lenta"));
        let held = Held::new(&slow);
        rig.open(&slow);
        rig.stands_still(&held);
        rig.player.choose(0);
        drop(held);
        rig.opened(5);
        assert_eq!(rig.titles(), ["uma", "outra", "lenta"]);
        rig.assert_plays("uma");
        // nor starts it when it was paused
        let held = Held::new(&slower);
        rig.open(&slower);
        rig.stands_still(&held);
        rig.player.toggle();
        drop(held);
        rig.opened(5);
        assert_eq!(rig.titles().len(), 4);
        assert_eq!(rig.player.state(), State::Paused);
    });
}

#[test]
fn nothing_is_written_to_the_fila_by_a_reading_that_outlives_whoever_asked_for_it() {
    rig(|rig| {
        let slow = rig.list("lenta");
        let held = Held::new(&slow);
        rig.open(&slow);
        rig.stands_still(&held);
        rig.opener = None;
        drop(held);
        pump(&rig.context, 700);
        assert_eq!(rig.titles(), [""; 0]);
        assert!(rig.told.borrow().is_empty());
    });
}

/// Longer than a list may take and still play by itself.
const TOO_LATE: Duration = Duration::from_secs(31);

#[test]
fn a_list_that_answers_long_after_it_was_asked_for_does_not_cut_the_song_that_plays() {
    rig(|rig| {
        rig.open(&rig.list("uma"));
        rig.opened(5);
        let slow = rig.list("lenta");
        let held = Held::new(&slow);
        rig.open(&slow);
        rig.stands_still(&held);
        pump(&rig.context, TOO_LATE.as_millis() as u64);
        rig.assert_plays("uma");
        drop(held);
        rig.opened(5);
        assert_eq!(rig.titles(), ["uma", "lenta"]);
        pump(&rig.context, 500);
        rig.assert_plays("uma");
    });
}

#[test]
fn a_list_that_answers_long_after_it_was_asked_for_does_not_break_the_silence() {
    rig(|rig| {
        let slow = rig.list("lenta");
        let held = Held::new(&slow);
        rig.open(&slow);
        rig.stands_still(&held);
        pump(&rig.context, TOO_LATE.as_millis() as u64);
        drop(held);
        rig.opened(5);
        pump(&rig.context, 500);
        assert_eq!(rig.titles(), ["lenta"]);
        assert_eq!(rig.player.state(), State::Stopped);
        // it is there to be played
        rig.player.play();
        rig.assert_plays("lenta");
    });
}
