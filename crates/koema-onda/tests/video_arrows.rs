//! The arrows of the video page: five seconds, each to its side, and nothing while the place is not known.
//! No sound, no session bus, no screen (see `common`).

mod common;

use common::{lost::LostSink, *};
use gstreamer::prelude::Cast;
use gtk4 as gtk;
use koema_onda::{
    player::Player,
    track::Track,
    ui::{VideoPage, video::Action},
};

const SECOND: u64 = 1_000_000_000;

#[test]
fn the_arrows_move_five_seconds_each_to_its_side_and_nothing_with_no_place() {
    setup();
    let broadway = Broadway::start(95);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let sink = LostSink::over(&sink().0);
    let player = Player::new(sink.clone().upcast()).unwrap();
    let page = VideoPage::with_frame(&player, gtk::Label::new(None).upcast());
    let dir = temp();
    let path = path_in(&dir, "long.wav");
    write_wav(&path, 44100, &vec![800; 44100 * 30]);
    player.append(vec![Track::from_path(&path)]);
    player.play();
    wait(&context, 10, "it plays", || {
        player.position().is_some_and(|at| at > SECOND / 5)
    });
    // still from here on: each jump is measured alone
    player.pause();
    pump(&context, 200);
    let start = player.position().unwrap();
    let is_at = |place: u64, what: &str| {
        pump(&context, 200);
        let now = player.position().unwrap();
        assert!(now.abs_diff(place) < SECOND / 100, "{what}: {now}, not {place}");
    };
    page.do_action(Action::Forward);
    page.do_action(Action::Forward);
    is_at(start + 10 * SECOND, "twice forward");
    page.do_action(Action::Back);
    is_at(start + 5 * SECOND, "back");
    for action in [Action::Forward, Action::Back] {
        sink.lose(true);
        assert_eq!(player.position(), None);
        page.do_action(action);
        sink.lose(false);
        is_at(start + 5 * SECOND, "with no place known");
    }
}
