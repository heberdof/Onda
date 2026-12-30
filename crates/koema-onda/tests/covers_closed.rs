//! The covers Onda keeps tell what the person listens to: their folder and their files are for the person alone, also
//! where an earlier Onda left them open. Folders of the test's own, a private display, no sound.

mod common;

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use common::*;
use gtk::{
    gdk_pixbuf::{Colorspace, Pixbuf},
    prelude::*,
};
use gtk4 as gtk;
use koema_onda::{cover, look::Look, player::Player, ui::Ui};

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let all = fs::read_dir(folder).unwrap().map(|file| file.unwrap().path());
    all.filter(|path| path.is_file()).collect()
}

#[test]
fn the_covers_kept_are_for_the_person_alone() {
    setup();
    let dir = temp();
    let picture = path_in(&dir, "cover.png");
    let red = Pixbuf::new(Colorspace::Rgb, false, 8, 600, 600).unwrap();
    red.fill(0xE0_20_30_FF);
    red.savev(&picture, "png", &[]).unwrap();
    let song = path_in(&dir, "Pedra.wav");
    write_wav(&song, 44_100, &[900; 4_410]);

    // where there was no folder: the cover, the small one beside it and the card of an album
    let covers = path_in(&dir, "caches/covers");
    cover::keep_file(&covers, &picture).unwrap();
    cover::for_card(&covers, &song).unwrap();
    assert_eq!((mode(&covers), mode(&covers.join("cards"))), (0o700, 0o700));
    let cards = files_in(&covers.join("cards"));
    let kept = files_in(&covers);
    assert_eq!((kept.len(), cards.len()), (2, 1));
    for file in kept.iter().chain(&cards) {
        assert_eq!(mode(file), 0o600, "{}", file.display());
    }

    // where an earlier Onda left it open: closed as Onda opens, with what is in it as it was
    let covers = cover::cache_dir();
    assert!(!covers.exists(), "{} is not of this test", covers.display());
    fs::create_dir_all(&covers).unwrap();
    fs::set_permissions(&covers, fs::Permissions::from_mode(0o755)).unwrap();
    fs::copy(&picture, covers.join("old.png")).unwrap();
    let broadway = Broadway::start(191);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gio::Cancellable>).ok();
    let player = Player::new(sink().0).unwrap();
    let _ui = Ui::new(&app, &player, &Look::new(true));
    assert_eq!(mode(&covers), 0o700);
    assert_eq!(
        fs::read(covers.join("old.png")).unwrap(),
        fs::read(&picture).unwrap()
    );
}
