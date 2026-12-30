//! "Limpar" can be pressed as soon as something is in the Fila, whichever way it came, and not when nothing is. On a
//! private display and a private bus, no sound. The chooser's answer and the drop are values the test makes. What `app.rs` does
//! with a file named on the command line or asked for on the bus is written again here: that the program itself opens it
//! is seen in `program.rs` and in `open_uri_program.rs`, which do not look at the button.

mod common;
mod widgets;

use std::{cell::RefCell, path::PathBuf};

use common::*;
use glib::variant::ToVariant;
use gtk::{gdk, gio, prelude::*};
use gtk4 as gtk;
use koema_onda::{
    indexer::Report,
    library::{Kept, Song},
    look::Look,
    mpris::{self, Hooks, Service},
    player::Player,
    ui::{Page, Ui},
};

struct Scene {
    ui: Ui,
    player: Player,
    context: glib::MainContext,
    wrong: RefCell<Vec<String>>,
}

impl Scene {
    /// Waits for "Limpar" to be so; what is not is told at the end, with the other ways.
    fn clear_is(&self, on: bool, when: &str) {
        for _ in 0..60 {
            pump(&self.context, 50);
            if self.ui.fila.clear.is_sensitive() == on && self.player.is_empty() != on {
                return;
            }
        }
        let (is, tracks) = (self.ui.fila.clear.is_sensitive(), self.player.len());
        self.wrong
            .borrow_mut()
            .push(format!("{when}: can be pressed: {is}, with {tracks} in the Fila"));
        self.player.clear();
        pump(&self.context, 300);
    }

    /// Something comes to an empty Fila by this way, and is cleared by the button.
    fn comes(&self, way: &str, come: impl FnOnce(&Self)) {
        self.clear_is(false, &format!("before {way}"));
        come(self);
        self.clear_is(true, way);
        self.ui.fila.clear.emit_clicked();
        self.clear_is(false, &format!("cleared after {way}"));
    }
}

fn chosen(path: &PathBuf) -> gio::ListModel {
    let store = gio::ListStore::new::<gio::File>();
    store.append(&gio::File::for_path(path));
    store.upcast()
}

// GTK has one display for the whole process: one test goes through all the ways
#[test]
fn clear_can_be_pressed_whichever_way_the_tracks_came_and_not_when_there_are_none() {
    setup();
    let broadway = Broadway::start(175);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let bus = Bus::start("clear");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .flags(gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1000, 800);
    ui.window.present();
    let dir = temp();
    ui.biblioteca.set_settings_home(dir.path());
    let file = path_in(&dir, "uma.wav");
    let folder = path_in(&dir, "album");
    std::fs::create_dir(&folder).unwrap();
    for path in [&file, &folder.join("outra.wav")] {
        write_wav(path, 44100, &[800; 4000]);
    }
    let s = Scene {
        context: glib::MainContext::default(),
        wrong: RefCell::default(),
        player: player.clone(),
        ui: ui.clone(),
    };

    s.comes("the files", |s| s.ui.chosen(Ok(chosen(&file))));
    s.comes("the folder", |s| s.ui.chosen(Ok(chosen(&folder))));

    let controllers = ui.window.observe_controllers();
    let target = controllers
        .iter::<glib::Object>()
        .flatten()
        .find_map(|one| one.downcast::<gtk::DropTarget>().ok())
        .expect("the window takes drops");
    s.comes("the drop", |_| {
        let files = gdk::FileList::from_array(&[gio::File::for_path(&file)]).to_value();
        let taken = target.emit_by_name::<bool>("drop", &[&glib::BoxedValue(files), &10.0f64, &10.0f64]);
        // one that is not taken leaves the Fila with nothing, and that is told below
        println!("the drop: taken {taken}");
    });

    let of_the_app = ui.clone();
    app.connect_open(move |_, files, _| {
        let paths: Vec<_> = files.iter().filter_map(|file| file.path()).collect();
        of_the_app.open_paths(&paths, true);
    });
    s.comes("the command line", |_| {
        app.open(&[gio::File::for_path(&file)], "")
    });

    let of_the_bus = ui.clone();
    let hooks = Hooks {
        raise: Box::new(|| {}),
        quit: Box::new(|| {}),
        open: Box::new(move |path| of_the_bus.open_paths(&[path], true)),
    };
    let _service = Service::start(&bus.connect(), &player, hooks).unwrap();
    let client = bus.connect();
    s.comes("the bus", |s| {
        let uri = gio::File::for_path(&file).uri();
        let call = client.call_future(
            Some(mpris::BUS_NAME),
            mpris::PATH,
            mpris::PLAYER,
            "OpenUri",
            Some(&(uri.as_str(),).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            3000,
        );
        s.context.block_on(call).unwrap();
    });

    let song = Song {
        sound: file.clone(),
        title: "Uma".into(),
        duration: Some(1_000_000_000),
        ..Song::default()
    };
    let kept = Kept {
        id: (1, 0),
        added: 1,
        song,
    };
    ui.show(Page::Biblioteca);
    ui.biblioteca.tell(Report::default());
    ui.biblioteca.show(vec![kept]);
    let list = widgets::list_of(&ui.window, true);
    wait(&s.context, 20, "the song is in the library", || {
        list.model().is_some_and(|songs| songs.n_items() == 1)
    });
    let from_the_library = || {
        ui.show(Page::Biblioteca);
        list.emit_by_name::<()>("activate", &[&0u32]);
    };
    s.comes("the library", |_| from_the_library());

    // the way back: to a Fila with something, and to one with nothing
    let undo = || {
        let back = widgets::all_widgets(&ui.window)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.is_mapped() && button.label().is_some_and(|label| label == "Desfazer"));
        // with no way back the Fila stays as it is, and what is looked at next tells
        if let Some(back) = back {
            back.emit_clicked();
        }
    };
    s.comes("the undo, of a Fila that had something", |s| {
        s.ui.open_paths(std::slice::from_ref(&folder), false);
        wait_opened(&s.ui);
        pump(&s.context, 500);
        from_the_library();
        pump(&s.context, 300);
        undo();
        let back = s.player.tracks().first().map(|track| track.path.clone());
        if back.as_ref() != Some(&folder.join("outra.wav")) {
            s.wrong.borrow_mut().push(format!(
                "the undo, of a Fila that had something: {back:?} is there"
            ));
        }
    });
    from_the_library();
    s.clear_is(true, "the library again");
    undo();
    s.clear_is(false, "the undo, of a Fila that had nothing");

    let wrong = s.wrong.into_inner();
    assert!(wrong.is_empty(), "{wrong:#?}");
}
