//! With the question about the tracks the device does not take on the screen, the option that turns the mode off, in the
//! window beneath, is out of the person's reach: a click there does nothing and the keyboard stays in the question. On
//! a KWin of the test's own, with no screen, and with its pointer and keys.
//!
//! By hand, on a computer that has `kwin_wayland`:
//!
//! ```sh
//! cargo test --offline --locked -p koema-onda --test refused_mode_off_kwin -- --ignored --nocapture
//! ```

mod common;
mod kwin;

use common::{refused::scene, *};
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, ui::Page};

const TAB: u32 = 15;

#[test]
#[ignore = "by hand: it needs kwin_wayland"]
fn the_option_of_the_mode_is_out_of_reach_while_the_question_waits() {
    setup();
    let bus = Bus::start("kwin");
    let (_kwin, socket) = kwin::start(&bus);
    gtk::init().expect("GTK starts on the KWin of the test");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let mut mouse = kwin::Mouse::new(&socket);
    let s = scene(&app, &Look::new(true), (1280, 900));
    s.ui.window.maximize();
    s.ui.show(Page::Settings);
    pump(&s.context, 1000);
    let shared = &s.ui.settings.shared;
    // where the option is: found by going over the screen
    let mut places = (40..860)
        .step_by(10)
        .flat_map(|y| (260..1240).step_by(40).map(move |x| (x, y)));
    let place = places
        .find(|&(x, y)| {
            mouse.go(x, y);
            pump(&s.context, 12);
            shared.state_flags().contains(gtk::StateFlags::PRELIGHT)
        })
        .expect("the option is on the screen");
    let place = (place.0 + 40, place.1 + 10);
    // the same click works when nothing is over the window
    choose_exclusive(&s.ui);
    pump(&s.context, 800);
    mouse.go(place.0, place.1);
    mouse.click(&s.context, 50);
    pump(&s.context, 800);
    assert!(!s.player.exclusive_wanted(), "a click there turns the mode off");

    s.player.play_index(4);
    wait(&s.context, 20, "it sounds", || s.shared.frames() > 22050);
    choose_exclusive(&s.ui);
    wait(&s.context, 20, "the volume warning", || s.ui.warning().is_some());
    s.ui.warning().unwrap().go.emit_clicked();
    wait(&s.context, 20, "the question", || s.ui.asking().is_some());
    pump(&s.context, 1000);
    let question = s.ui.asking().unwrap();
    mouse.go(place.0 + 5, place.1);
    mouse.click(&s.context, 50);
    pump(&s.context, 800);
    assert!(s.player.exclusive_wanted() && s.ui.asking().is_some(), "a click");
    for _ in 0..6 {
        mouse.key(TAB);
        pump(&s.context, 200);
        let focus = GtkWindowExt::focus(&question.window);
        let answers = [question.skip.clone().upcast(), question.shared.clone().upcast()];
        assert!(
            focus.is_some_and(|focus| answers.contains(&focus)),
            "the keyboard"
        );
        assert!(question.window.is_active() && !s.ui.window.is_active());
    }
}
