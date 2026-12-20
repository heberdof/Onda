//! Closing the big window ends the program, also when the small window and the warnings, hidden, are
//! still the application's.

mod common;

use std::{cell::RefCell, rc::Rc, time::Duration};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, player::Player, ui::Ui};

#[test]
fn closing_the_big_window_ends_the_program() {
    setup();
    let broadway = Broadway::start(41);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTestClosing")
        .build();
    let (sink, _capture) = sink();
    let player = Player::new(sink).unwrap();
    let kept: Rc<RefCell<Option<Ui>>> = Rc::default();
    let k = kept.clone();
    app.connect_activate(move |app| {
        let ui = Ui::new(app, &player, &Look::new(true));
        ui.window.present();
        let window = ui.window.clone();
        glib::timeout_add_local_once(Duration::from_millis(500), move || {
            window.close();
        });
        *k.borrow_mut() = Some(ui);
    });
    glib::timeout_add_local_once(Duration::from_secs(10), || {
        panic!("the program was still running 10 s after its window closed");
    });
    let code = app.run_with_args(&[] as &[&str]);
    assert_eq!(code, glib::ExitCode::SUCCESS);
    assert!(kept.borrow().is_some(), "the window was made");
}
