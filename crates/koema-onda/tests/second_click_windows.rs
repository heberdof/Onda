//! Every window of Onda that opens or closes over another says so, and every one of them listens: with no pointer, as the
//! private display ends itself on some of their drawings with one. A device of the test's own, no sound.

mod common;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, ui::Page};
use refused::Scene;
use std::time::Instant;

/// How long a closing is remembered here, in milliseconds.
const TIME: u32 = 1000;

fn listens(window: &impl IsA<gtk::Widget>) -> bool {
    window
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|controller| controller.downcast::<gtk::EventController>().ok())
        .any(|controller| controller.name().is_some_and(|name| name == "second-click"))
}

#[test]
fn each_window_that_opens_or_closes_over_another_tells_of_it_and_each_listens() {
    setup();
    let display = Broadway::start(105);
    display.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let warned = |s: &Scene| {
        choose_exclusive(&s.ui);
        s.player.play();
        wait(&s.context, 20, "the volume warning", || s.ui.warning().is_some());
        assert!(listens(&s.ui.warning().unwrap().window));
    };
    let asked = |s: &Scene| {
        s.ask();
        assert!(listens(&s.ui.asking().unwrap().window));
    };
    type Step<'a> = &'a dyn Fn(&Scene);
    let ways: [(&str, Step, Step); 12] = [
        ("the warning opens", &|s| s.player.play(), &|s| {
            choose_exclusive(&s.ui)
        }),
        ("the question opens", &warned, &|s| {
            s.ui.warning().unwrap().go.emit_clicked();
            // that closing is forgotten when the song that is not taken has its turn
            let start = Instant::now();
            wait(&s.context, 120, "the question", || {
                pump(&s.context, 5);
                s.ui.asking().is_some()
            });
            assert!(start.elapsed().as_millis() > u128::from(TIME), "it came too soon");
        }),
        ("go on", &warned, &|s| s.ui.warning().unwrap().go.emit_clicked()),
        ("cancel", &warned, &|s| {
            s.ui.warning().unwrap().cancel.emit_clicked()
        }),
        ("skip", &asked, &|s| s.ui.asking().unwrap().skip.emit_clicked()),
        ("shared", &asked, &|s| {
            s.ui.asking().unwrap().shared.emit_clicked()
        }),
        ("the Fila is cleared", &asked, &|s| s.player.clear()),
        ("to the small window", &|_| (), &|s| s.ui.enter_mini()),
        ("back from it", &|s| s.ui.enter_mini(), &|s| {
            s.ui.mini.back.emit_clicked()
        }),
        ("asked for again", &|s| s.ui.enter_mini(), &|s| s.ui.present()),
        ("the folder chooser", &|_| (), &|s| {
            let closed = glib::Error::new(gtk::DialogError::Dismissed, "closed");
            s.ui.folders.chosen(Err(closed))
        }),
        ("the file chooser", &|_| (), &|s| {
            s.ui.chosen(Ok(gtk::gio::ListStore::new::<gtk::gio::File>().upcast()))
        }),
    ];
    let mut wrong = Vec::new();
    for (what, before, closes) in ways {
        let s = refused::scene(&app, &Look::new(true), (1000, 700));
        s.player.set_settings_home(s.dir.path().to_path_buf());
        s.ui.show(Page::Settings);
        assert!(listens(&s.ui.window));
        if !listens(&s.ui.mini.window) {
            wrong.push("the small window does not listen");
        }
        before(&s);
        // what closed until here is forgotten
        pump(&s.context, u64::from(TIME) + 100);
        assert!(
            !s.ui.second_click.is_second(0, TIME),
            "{what}: nothing closed yet"
        );
        closes(&s);
        let start = Instant::now();
        while !s.ui.second_click.is_second(0, TIME) {
            if start.elapsed().as_secs() > 3 {
                wrong.push(what);
                break;
            }
            pump(&s.context, 10);
        }
        // after one closes, a pointer that moves away chooses; one that opens is not answered so
        let opens = what.ends_with("opens") || what == "to the small window";
        if s.ui.second_click.ends_by_moving() == opens {
            wrong.push(Box::leak(
                format!("{what}: said the other way round").into_boxed_str(),
            ));
        }
        s.ui.window.destroy();
        s.ui.mini.window.destroy();
        pump(&s.context, 200);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
