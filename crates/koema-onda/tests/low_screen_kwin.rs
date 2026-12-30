//! The window maximised on a low screen with the text at 150 %, by hand: a KWin with no screen of its own, on a bus of
//! the test's. No window on any real screen, no sound.

mod common;
mod kwin;
mod widgets;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    indexer::Report,
    library::{Kept, Problem, Song},
    look::Look,
    ui::{Page, Ui},
};
use widgets::*;

fn library_songs() -> Vec<Kept> {
    let song = |at: i64| Kept {
        id: (at, 0),
        added: at,
        song: Song {
            sound: format!("/nowhere/{at}.flac").into(),
            title: format!("Faixa {at}"),
            ..Song::default()
        },
    };
    (0..30).map(song).collect()
}

/// The screen of 1366 by 768 that many laptops have, less a panel of 48 points.
const ROOM: (u32, u32) = (1366, 768 - 48);

#[test]
#[ignore = "by hand, as it needs kwin_wayland"]
fn the_window_fits_a_low_screen_with_larger_text() {
    setup();
    let bus = Bus::start("kwin");
    let (_kwin, _socket) = kwin::start_sized(&bus, ROOM.0, ROOM.1);
    unsafe { std::env::set_var("LC_ALL", "pt_BR.utf8") };
    gtk::init().unwrap();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let locale = temp();
    let po = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    for lang in ["en", "es"] {
        let folder = locale.path().join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&folder).unwrap();
        let mut made = std::process::Command::new("msgfmt");
        made.arg("-o").arg(folder.join("koema-onda.mo"));
        assert!(
            made.arg(po.join(format!("{lang}.po")))
                .status()
                .unwrap()
                .success()
        );
    }
    let mut look = Look::new(true);
    look.text_scale = 1.5;
    let mut most = 0;
    for lang in ["pt_BR", "en", "es"] {
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        for page in [Page::Biblioteca, Page::Fila] {
            let ui = Ui::new(&app, &player_with_songs(6), &look);
            ui.bar.freeze();
            ui.window.maximize();
            ui.window.present();
            ui.show(page);
            ui.biblioteca.show(library_songs());
            wait(&context, 10, "it takes the whole screen", || {
                ui.window.width() == ROOM.0 as i32
            });
            pump(&context, 1000);
            for notice in [false, true] {
                if notice {
                    ui.biblioteca.tell(Report {
                        problem: Some(Problem::Damaged("/nowhere/a.db".into())),
                        ..Report::default()
                    });
                    ui.biblioteca.say_replaced();
                    ui.fila
                        .say("Não toca: Farol de Papel. Não é um arquivo de som nem de vídeo.");
                }
                // as it opens on a screen this wide, and folded by the person
                for folded in [false, true] {
                    ui.fold(folded);
                    pump(&context, 1000);
                    let asks = ui.window.measure(gtk::Orientation::Vertical, ui.window.width()).0;
                    let (wide, high) = (ui.window.width(), ui.window.height());
                    let foot = ui.bar.root.compute_bounds(&ui.window).unwrap();
                    println!(
                        "{lang}, {page:?}, notice {notice}, side bar folded {folded}: asks for {asks}, is {wide}x{high}, \
                         the player ends at {}",
                        foot.y() + foot.height()
                    );
                    most = most.max(high).max(asks);
                }
                ui.fold(false);
            }
            // the whole screen has no title bar: there is height for the bar to float
            ui.window.fullscreen();
            wait(
                &context,
                10,
                "it takes the whole screen, with no title bar",
                || !ui.header_shown(),
            );
            pump(&context, 1000);
            let foot = ui.bar.root.compute_bounds(&ui.window).unwrap();
            assert_eq!(
                (ui.window.height(), foot.y() + foot.height()),
                (ROOM.1 as i32, ROOM.1 as f32 - 12.0),
                "{lang}, {page:?}, full screen"
            );
            ui.window.destroy();
            pump(&context, 300);
        }
    }
    assert!(most <= ROOM.1 as i32, "{most}");
}
