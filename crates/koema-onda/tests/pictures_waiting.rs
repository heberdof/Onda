//! What the window says of an opening that takes long, and of one that came too late to play by itself, in the three
//! languages: that the window still fits a low screen, and pictures of it, drawn to PNG files through GTK on a private
//! display, no window on any real screen.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private folder, which is
//! removed at the end.

mod common;
mod widgets;

use std::path::Path;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    failure::Failure,
    i18n,
    look::Look,
    opener::left_out_text,
    scan::Why,
    ui::{Ui, came_unplayed},
};
use widgets::*;

fn compile_catalogues(into: &Path) {
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    for lang in ["en", "es"] {
        let dir = into.join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        let compiled = std::process::Command::new("msgfmt")
            .arg("-o")
            .arg(dir.join("koema-onda.mo"))
            .arg(po.join(format!("{lang}.po")))
            .status();
        assert!(compiled.expect("msgfmt is installed").success());
    }
}

#[test]
fn what_is_said_of_a_slow_opening_fits_the_window_in_each_language() {
    setup();
    let broadway = Broadway::start(109);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    assert_eq!(
        gtk::gdk::Display::default().unwrap().type_().name(),
        "GdkBroadwayDisplay"
    );
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let locales = temp();
    compile_catalogues(locales.path());
    std::fs::create_dir_all(pictures_dir()).unwrap();
    // each in a window of its own: the private display ends itself now and then in one that changes much
    let draw =
        |scale: f64, dark: bool, left_out: &str, failure: &str, waiting: bool, end: bool, name: &str| {
            let mut look = Look::new(dark);
            look.text_scale = scale;
            let ui = Ui::new(&app, &player_with_songs(5), &look);
            ui.bar.freeze();
            ui.window.set_default_size(1000, 700);
            ui.window.present();
            pump(&context, 500);
            ui.fila.say_left_out(left_out);
            ui.fila.say(failure);
            ui.fila.show_waiting(waiting);
            pump(&context, 400);
            let height = || ui.window.measure(gtk::Orientation::Vertical, 1000).0;
            let what = format!("{name}: {} high", height());
            wait(&context, 10, &what, || height() <= 768 - 48);
            let said = ui.fila.notice_text();
            let label = all_widgets(&ui.window)
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                .find(|label| label.is_mapped() && label.text() == said)
                .unwrap();
            wait(&context, 10, "the words are drawn whole", || {
                label.height() >= label.layout().pixel_size().1
            });
            assert!(!label.layout().is_ellipsized(), "{name}");
            if end {
                let scroll = label
                    .ancestor(gtk::ScrolledWindow::static_type())
                    .and_downcast::<gtk::ScrolledWindow>()
                    .unwrap();
                wait(&context, 10, "it scrolls", || scroll.can_focus());
                scroll.vadjustment().set_value(f64::MAX);
                pump(&context, 200);
            }
            println!(
                "{name}: {} lines drawn, {} high",
                label.layout().line_count(),
                height()
            );
            shoot(&ui.window, &context, &pictures_dir().join(format!("{name}.png")));
            ui.window.destroy();
            pump(&context, 200);
            said
        };
    for lang in ["pt", "en", "es"] {
        // SAFETY: the one test of this binary; nothing else reads the environment meanwhile.
        unsafe {
            std::env::set_var("LC_ALL", "en_US.utf8");
            std::env::set_var("LANGUAGE", lang);
        }
        i18n::init(locales.path());
        assert_eq!(came_unplayed().starts_with("O que"), lang == "pt", "{lang}");
        for (dark, theme) in [(true, "escuro"), (false, "claro")] {
            let name = format!("abrindo-{theme}-{lang}");
            draw(1.0, dark, "", "", true, false, &name);
            let name = format!("demorou-{theme}-{lang}");
            draw(1.0, dark, &came_unplayed(), "", false, false, &name);
        }
        // how many files were left out, the first three by name, and that there were more
        let mut files: Vec<_> = (1..=7)
            .map(|at| (format!("{at:02}.wav").into(), Why::Missing))
            .collect();
        files.push(("lista.m3u".into(), Why::ListCut(true)));
        let six = format!("{}\n{}", came_unplayed(), left_out_text(&files));
        let failure = i18n::fill(
            i18n::gettext("Não toca: {}. {} A Fila segue para a próxima."),
            &["Ciranda", &Failure::NotMedia.sentence()],
        );
        for scale in [1.0, 1.25, 1.5] {
            let name = format!("tudo-{scale}-{lang}");
            let said = draw(scale, true, &six, &failure, true, false, &name);
            for part in [&six, &failure, &i18n::gettext("Ainda abrindo o que você pediu…")] {
                assert!(said.contains(part.as_str()), "{said}");
            }
        }
        if lang != "pt" {
            continue;
        }
        for (dark, theme) in [(true, "escuro"), (false, "claro")] {
            for (end, place) in [(false, "topo"), (true, "fim")] {
                let name = format!("rolando-{place}-{theme}-{lang}");
                draw(1.5, dark, &six, &failure, true, end, &name);
            }
        }
    }
}
