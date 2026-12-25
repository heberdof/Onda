//! A big folder opened with the window on the screen: the window goes on answering while the files are read.
//! What is counted is how many times the Fila is told to draw and what of it is made again, not seconds. On a
//! private display, no window on any real screen, no sound.

mod common;
mod widgets;

use std::{cell::Cell, path::Path, rc::Rc};

use common::*;
use gtk::{gdk, prelude::*};
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::{Event, Player},
    ui::Ui,
};
use widgets::*;

/// The biggest side, in pixels, of a cover in a row: it is drawn with 40 points.
const ROW_COVER: i32 = 80;

fn rows(ui: &Ui) -> Vec<gtk::Widget> {
    let mut found = all_widgets(&ui.window);
    found.retain(|widget| {
        widget.is::<gtk::ListBoxRow>()
            && widget
                .first_child()
                .is_some_and(|line| line.has_css_class("faixa"))
    });
    found
}

fn cover_of(row: &gtk::Widget) -> Option<gdk::Paintable> {
    let mut found = Vec::new();
    walk(row, &mut found);
    found.iter().find_map(|widget| {
        let image = widget.downcast_ref::<gtk::Image>()?;
        image.has_css_class("faixa-capa").then(|| image.paintable())?
    })
}

/// Opens `folder` over an empty Fila and waits for `done`. The Fila was told to draw once a turn at most: a turn
/// is a tenth of a second, and before the first the Fila was emptied and filled.
fn open(ui: &Ui, folder: &Path, what: &str, done: impl Fn(&Player) -> bool) {
    let told = Rc::new(Cell::new(0));
    ui.player.clear();
    let count = told.clone();
    ui.player.connect(move |event| {
        if matches!(event, Event::Queue) {
            count.set(count.get() + 1);
        }
    });
    let start = std::time::Instant::now();
    ui.open_paths(&[folder.to_owned()], false);
    wait(&glib::MainContext::default(), 240, what, || done(&ui.player));
    // the files read and the files that failed are told each once a turn
    let most = 2 * (start.elapsed().as_millis() / 100) + 3;
    assert!(
        told.get() <= most,
        "{what}: told {} times, {most} at most",
        told.get()
    );
}

#[test]
fn a_big_folder_is_drawn_once_a_turn_and_its_rows_share_one_small_cover() {
    setup();
    let broadway = Broadway::start(99);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1000, 600);
    ui.window.present();
    pump(&context, 500);

    let songs: usize = std::env::var("ONDA_SONGS").map_or(1000, |songs| songs.parse().unwrap());
    let dir = temp();
    let folder = path_in(&dir, "disco");
    std::fs::create_dir(&folder).unwrap();
    for song in 0..songs {
        write_wav(&folder.join(format!("{song:04}.wav")), 44100, &[300; 441]);
    }
    let picture =
        gdk::gdk_pixbuf::Pixbuf::new(gdk::gdk_pixbuf::Colorspace::Rgb, false, 8, 1400, 700).unwrap();
    picture.fill(0x2060_A0FF);
    picture.savev(folder.join("cover.png"), "png", &[]).unwrap();
    open(&ui, &folder, "the songs are read", |player| {
        player.tracks().iter().all(|track| track.read)
    });

    let before = rows(&ui);
    assert_eq!(before.len(), songs);
    let first = cover_of(&before[0]).expect("the row shows the cover");
    let size = (first.intrinsic_width(), first.intrinsic_height());
    assert_eq!(
        size,
        (ROW_COVER, ROW_COVER / 2),
        "small, and as wide for its height as it was"
    );
    assert!(
        before.iter().all(|row| cover_of(row).as_ref() == Some(&first)),
        "one picture for all"
    );

    // a song that changes has its row made again, and only its row
    player.update(player.tracks()[1].id, |track| track.title = "Outra".into());
    let after = rows(&ui);
    let changed: Vec<_> = (0..songs).filter(|&at| before[at] != after[at]).collect();
    assert_eq!((after.len(), changed), (songs, vec![1]));

    // files that cannot be read, each told why
    let broken = path_in(&dir, "vazios");
    std::fs::create_dir(&broken).unwrap();
    for song in 0..songs.min(400) {
        std::fs::write(broken.join(format!("{song:04}.mp3")), "").unwrap();
    }
    open(&ui, &broken, "the files that do not play are told", |player| {
        player.tracks().iter().all(|track| track.failure.is_some())
    });
}
