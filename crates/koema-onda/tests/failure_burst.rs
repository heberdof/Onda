//! Many songs that do not play, one after another: each is on the screen, and the screen reader is told of few, the last
//! one among them. A private Broadway display and files written by the test, no window on any real screen, no sound.

mod common;
mod widgets;

use std::time::{Duration, Instant};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::Player,
    ui::{ANNOUNCED, PACE, Ui},
};
use widgets::*;

/// In the place of the second without another and of the five seconds between two: the test does not wait for them.
const QUIET: Duration = Duration::from_millis(200);
const APART: Duration = Duration::from_millis(1500);
/// After this nothing is left to be said, and the next one is said at once.
const ALL_QUIET: u64 = 2000;

const MANY: usize = 300;
const GONE: usize = 40;

#[test]
fn a_folder_of_songs_that_do_not_play_is_not_said_song_by_song() {
    setup();
    PACE.set((QUIET, APART));
    let broadway = Broadway::start(111);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    pump(&context, 500);

    let dir = temp();
    let folder = dir.path().join("Ruins");
    std::fs::create_dir(&folder).unwrap();
    for at in 0..MANY {
        std::fs::write(folder.join(format!("ruim {at:03}.mp3")), "isto nao e som").unwrap();
    }
    // what is announced until all is quiet, with the time since `begun`, and whether the last is the one on the screen
    let said_since = |begun: Instant| {
        pump(&context, ALL_QUIET);
        let said = ANNOUNCED.take();
        println!(
            "{} said in {:?}: {:?} … {:?}",
            said.len(),
            begun.elapsed(),
            said.first(),
            said.last()
        );
        assert_eq!(
            said.last(),
            Some(&ui.fila.notice_text()),
            "the last is on the screen"
        );
        // one, and one more for each time that has to pass between two
        assert!(
            said.len() <= 1 + begun.elapsed().div_duration_f64(APART) as usize,
            "{said:?}"
        );
        said
    };

    let begun = Instant::now();
    ui.open_paths(&[folder], false);
    wait(&context, 120, "each is known not to play", || {
        player.len() == MANY && player.tracks().iter().all(|track| track.failure.is_some())
    });
    said_since(begun);

    // songs that were good when they were read, and are gone when they are played: the Fila skips one after another
    let folder = dir.path().join("Some");
    std::fs::create_dir(&folder).unwrap();
    for at in 0..GONE {
        write_wav(&folder.join(format!("some {at:03}.wav")), 44100, &[300; 441]);
    }
    player.clear();
    ui.open_paths(std::slice::from_ref(&folder), false);
    wait(&context, 120, "each is read", || {
        player.len() == GONE && player.tracks().iter().all(|track| track.duration.is_some())
    });
    std::fs::remove_dir_all(&folder).unwrap();
    pump(&context, ALL_QUIET);
    ANNOUNCED.take();
    let begun = Instant::now();
    player.play_index(0);
    wait(&context, 120, "each was tried", || {
        player.tracks().iter().all(|track| track.failure.is_some())
    });
    let said = said_since(begun);
    assert!(
        said[0].starts_with("Não toca: some 000."),
        "the first is said at once: {said:?}"
    );

    // one that is found not to play and played at the same time is said once: the two may come far apart on a busy machine
    const FAR: Duration = Duration::from_secs(4);
    PACE.set((QUIET, FAR));
    for round in 0..2 {
        player.clear();
        pump(&context, FAR.as_millis() as u64);
        ANNOUNCED.take();
        let alone = dir.path().join(format!("sozinha {round}.mp3"));
        std::fs::write(&alone, "isto nao e som").unwrap();
        ui.open_paths(&[alone], true);
        wait(&context, 30, "it is told", || {
            ui.fila.notice_text().contains("sozinha")
        });
        pump(&context, FAR.as_millis() as u64 + 500);
        let said = ANNOUNCED.take();
        println!("{said:?}, and on the screen {:?}", ui.fila.notice_text());
        assert_eq!(said.len(), 1, "{said:?}");
    }
    PACE.set((QUIET, APART));

    // whichever of the two comes first, however late the other is
    let (short, long) = ("Não toca: X.", "Não toca: X. A Fila segue para a próxima.");
    let said_of = |first: &dyn Fn(), then: &dyn Fn()| {
        pump(&context, ALL_QUIET);
        ANNOUNCED.take();
        first();
        pump(&context, 600);
        then();
        assert_eq!(ui.fila.notice_text(), long);
        pump(&context, ALL_QUIET);
        ANNOUNCED.take()
    };
    let found = |id| ui.fila.say_unplayable(id, short, "");
    let skipped = |id| ui.fila.say_skipped(id, long, "");
    assert_eq!(said_of(&|| found(1001), &|| skipped(1001)), [short]);
    assert_eq!(said_of(&|| skipped(1002), &|| found(1002)), [long]);
    // two songs are two failures
    assert_eq!(said_of(&|| found(1003), &|| skipped(1004)), [short, long]);

    // anything else is said at once, and what it takes the place of on the screen is not said after it
    pump(&context, ALL_QUIET);
    ANNOUNCED.take();
    found(1005);
    ui.fila.say("Outra coisa.");
    assert_eq!(ANNOUNCED.take(), ["Outra coisa."]);
    pump(&context, ALL_QUIET);
    assert_eq!(ANNOUNCED.take(), [""; 0]);

    // when they are found one after another without end, the first is not told of only then
    pump(&context, ALL_QUIET);
    ANNOUNCED.take();
    let (begun, mut first) = (Instant::now(), None);
    for at in 1100..1180 {
        ui.fila.say_unplayable(at, &format!("Não toca: {at}."), "");
        pump(&context, 50);
        if first.is_none() && ANNOUNCED.with_borrow(|said| !said.is_empty()) {
            first = Some(begun.elapsed());
        }
    }
    let first = first.expect("one is said before the last is found");
    println!("the first is said after {first:?}");
    assert!(first < APART * 2);
    let said = said_since(begun);
    assert_eq!(said.last().unwrap(), "Não toca: 1179.");
    pump(&context, ALL_QUIET);

    // one that the device does not take is another kind: it is said whatever other failures come around it
    let refused = |at: u64| ui.fila.say_refused(at, &format!("Recusada {at}."));
    skipped(2001);
    refused(2002);
    assert_eq!(ANNOUNCED.take(), [long, "Recusada 2002."]);
    refused(2003);
    skipped(2004);
    assert_eq!(ui.fila.notice_text(), long);
    pump(&context, ALL_QUIET);
    let mut said = ANNOUNCED.take();
    said.sort();
    assert_eq!(said, [long, "Recusada 2003."]);
    // and many of them are not each said either
    pump(&context, ALL_QUIET);
    let begun = Instant::now();
    for at in 3000..3040 {
        refused(at);
        pump(&context, 50);
    }
    let said = said_since(begun);
    assert_eq!(said[0], "Recusada 3000.");
    // and what takes its place on the screen does not take it from who hears it
    for other in [&(|| ui.fila.say("Outra coisa.")) as &dyn Fn(), &|| {
        ui.fila.say_left_out("Outra coisa.")
    }] {
        pump(&context, ALL_QUIET);
        ANNOUNCED.take();
        refused(3100);
        refused(3101);
        other();
        let mut said = ANNOUNCED.take();
        said.retain(|words| !words.is_empty());
        assert_eq!(said, ["Recusada 3100.", "Recusada 3101.", "Outra coisa."]);
        pump(&context, ALL_QUIET);
        assert_eq!(ANNOUNCED.take(), [""; 0]);
    }
    // one that is said early is said then: the next is as far from it as from any other
    PACE.set((QUIET, FAR));
    pump(&context, FAR.as_millis() as u64);
    ANNOUNCED.take();
    refused(3200);
    refused(3201);
    assert_eq!(ANNOUNCED.take(), ["Recusada 3200."]);
    pump(&context, 2500);
    ui.fila.say("Outra coisa.");
    ANNOUNCED.take();
    refused(3202);
    let early = Instant::now();
    wait(&context, 20, "the next is said", || {
        ANNOUNCED.take().contains(&"Recusada 3202.".to_owned())
    });
    assert!(early.elapsed() > Duration::from_secs(3), "{:?}", early.elapsed());
    PACE.set((QUIET, APART));
    ui.fila.say_left_out("");
    // whoever closes the message has read it
    pump(&context, ALL_QUIET);
    refused(4000);
    refused(4001);
    skipped(4002);
    skipped(4003);
    let close = all_widgets(&ui.window)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .find(|button| button.is_mapped() && button.tooltip_text().as_deref() == Some("Fechar a mensagem"));
    ANNOUNCED.take();
    close.unwrap().emit_clicked();
    pump(&context, ALL_QUIET);
    assert_eq!(ANNOUNCED.take(), [""; 0]);
}
