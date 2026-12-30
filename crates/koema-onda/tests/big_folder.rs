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

fn cover_of(row: &gtk::Widget) -> Option<gdk::Paintable> {
    let mut found = Vec::new();
    walk(row, &mut found);
    found.iter().find_map(|widget| {
        let image = widget.downcast_ref::<gtk::Image>()?;
        image.has_css_class("faixa-capa").then(|| image.paintable())?
    })
}

/// The pictures of the cover where it is large: whole, not the small one of the rows.
fn large_covers(ui: &Ui) -> Vec<gdk::Paintable> {
    let images = all_widgets(&ui.window).into_iter();
    let shown = images.filter_map(|widget| widget.downcast_ref::<gtk::Image>()?.paintable());
    shown
        .filter(|picture| picture.intrinsic_width() == 1400)
        .collect()
}

/// Opens `folder` over an empty Fila and waits for `done`. In one pass of the main loop the Fila is told to draw
/// twice at most (the files read, and the files that failed), however fast or slow the machine is.
fn open(ui: &Ui, folder: &Path, what: &str, done: impl Fn(&Player) -> bool) {
    let told = Rc::new(Cell::new(0));
    ui.player.clear();
    let count = told.clone();
    ui.player.connect(move |event| {
        if matches!(event, Event::Queue) {
            count.set(count.get() + 1);
        }
    });
    ui.open_paths(&[folder.to_owned()], false);
    wait_opened(ui);
    let (start, mut most) = (std::time::Instant::now(), 0);
    while !done(&ui.player) {
        assert!(start.elapsed().as_secs() < 240, "timed out waiting for: {what}");
        told.set(0);
        glib::MainContext::default().iteration(true);
        most = most.max(told.get());
    }
    assert!(most <= 2, "{what}: told {most} times in one pass");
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

    let before = fila_lines(&ui.window);
    assert_eq!(fila_length(&ui.window), songs);
    let made = before.len();
    assert!(
        (2..=300).contains(&made),
        "only the rows near the screen are made: {made}"
    );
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

    let large = large_covers(&ui);
    assert!(
        large.len() >= 3,
        "in the bar, over the Fila and in the page of what plays"
    );
    assert!(
        large.iter().all(|picture| *picture == large[0]),
        "the cover is opened once"
    );

    // a song that changes has its row made again, and only its row; the cover is not opened again
    player.update(player.tracks()[1].id, |track| track.title = "Outra".into());
    let after = fila_lines(&ui.window);
    let changed: Vec<_> = (0..made).filter(|&at| before[at] != after[at]).collect();
    assert_eq!((after.len(), changed), (made, vec![1]));
    assert_eq!(fila_length(&ui.window), songs);
    assert_eq!(large_covers(&ui), large);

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
