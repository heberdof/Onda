//! A window whose library answers the person before the Fila of the last session is back: the disk takes long.

use std::{fs::File, path::Path};

use crate::{common::*, widgets::*};
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    keeper::Keeper,
    library::{Kept, KeptFila, Library, Song},
    look::Look,
    player::Player,
    track::Track,
    ui::{Page, Ui},
};

pub const SECOND: u64 = 1_000_000_000;

pub struct Early {
    pub ui: Ui,
    pub player: Player,
    pub context: glib::MainContext,
    pub list: gtk::ListView,
    keeper: Keeper,
    slow: Option<File>,
    home: tempfile::TempDir,
    _broadway: Broadway,
}

/// What is kept now, read as another program would: the titles, the current one and the place in it.
fn kept(home: &Path) -> (Vec<String>, Option<usize>, u64) {
    let fila = Library::open(home).unwrap().fila().unwrap();
    let titles = fila.tracks.into_iter().map(|track| track.title).collect();
    (titles, fila.current, fila.position)
}

impl Early {
    /// The last session left "a" and "b", in the first second of "b"; the library has "c", "d" and "e".
    pub fn new(screen: u32) -> Self {
        setup();
        let broadway = Broadway::start(screen);
        broadway.use_in_this_process();
        gtk::init().expect("GTK starts on the private display");
        let app = gtk::Application::builder()
            .application_id("org.koema.OndaTest")
            .build();
        app.register(None::<&gtk::gio::Cancellable>).ok();
        let home = temp();
        let sound = |name: &str| {
            let path = home.path().join(format!("{name}.wav"));
            write_wav(&path, 8000, &vec![300; 8000 * 60]);
            path
        };
        let tracks = ["a", "b"].map(|name| Track {
            of_library: true,
            ..Track::from_path(&sound(name))
        });
        let fila = KeptFila {
            tracks: tracks.into(),
            order: Vec::new(),
            current: Some(1),
            position: SECOND,
        };
        Library::open(home.path()).unwrap().keep_fila(&fila, 1).unwrap();

        let player = Player::new(sink().0).unwrap();
        let ui = Ui::new(&app, &player, &Look::new(true));
        ui.window.set_default_size(1000, 800);
        ui.window.present();
        // the opening of the library waits for this one
        let slow = File::open(home.path().join("onda/library.lock")).unwrap();
        slow.lock().unwrap();
        let keeper = ui.keep_fila(home.path());
        ui.show(Page::Biblioteca);
        let song = |(at, name): (i64, &str)| Kept {
            id: (at, 0),
            added: 0,
            song: Song {
                sound: sound(name),
                title: name.into(),
                ..Song::default()
            },
        };
        ui.biblioteca.show((1..).zip(["c", "d", "e"]).map(song).collect());
        let context = glib::MainContext::default();
        pump(&context, 500);
        Self {
            list: list_of(&ui.window, true),
            ui,
            player,
            context,
            keeper,
            slow: Some(slow),
            home,
            _broadway: broadway,
        }
    }

    pub fn fila(&self) -> Vec<String> {
        let tracks = self.player.tracks().into_iter();
        tracks.map(|track| track.title).collect()
    }

    /// The disk answers, a good while after the person asked.
    pub fn answers(&mut self) {
        pump(&self.context, 1000);
        self.slow = None;
    }

    pub fn until(&self, what: &str, done: impl FnMut() -> bool) {
        wait(&self.context, 20, what, done);
    }

    /// What the disk has once Onda is closed.
    pub fn close(self) -> (Vec<String>, Option<usize>, u64) {
        self.keeper.close();
        self.player.stop();
        kept(self.home.path())
    }
}
