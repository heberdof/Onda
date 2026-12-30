//! Choosing and dropping files and folders. What the file chooser answers and what is dropped are
//! values the test makes (`gio::File`, `FileList`, errors); the window decides what to do with them.
//! The chooser is also opened and closed on the private display. What a person does inside it
//! (browsing, clicking a file) and the drag of a real pointer are not exercised.

mod common;

use std::path::PathBuf;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::Player,
    ui::{Page, Ui},
};

fn files(paths: &[&PathBuf]) -> gtk::gio::ListStore {
    let store = gtk::gio::ListStore::new::<gtk::gio::File>();
    for path in paths {
        store.append(&gtk::gio::File::for_path(path));
    }
    store
}

/// The drop target of the window (the only controller of that kind), found as the toolkit sees it.
fn drop_target(window: &gtk::ApplicationWindow) -> gtk::DropTarget {
    window
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::DropTarget>().ok())
        .expect("the window takes drops")
}

/// What the window's drop target answers to a drop of `value`, through the signal the toolkit sends.
fn drop_on(target: &gtk::DropTarget, value: &glib::Value) -> bool {
    target.emit_by_name::<bool>("drop", &[&glib::BoxedValue(value.clone()), &10.0f64, &10.0f64])
}

#[test]
fn what_is_chosen_or_dropped_is_decided_apart_from_the_dialog_and_the_gesture() {
    setup();
    // the toolkit's own chooser, never the portal of a session
    unsafe {
        std::env::set_var("GTK_USE_PORTAL", "0");
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    let broadway = Broadway::start(70);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    assert_eq!(
        gtk::gdk::Display::default().unwrap().type_().name(),
        "GdkBroadwayDisplay",
        "not a real screen"
    );
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let (sink, _capture) = sink();
    let player = Player::new(sink).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1000, 700);
    ui.window.present();
    pump(&context, 500);

    let dir = temp();
    std::fs::create_dir_all(path_in(&dir, "album/disc2")).unwrap();
    let one = path_in(&dir, "one.wav");
    let two = path_in(&dir, "two.wav");
    let three = path_in(&dir, "three.wav");
    write_wav(&one, 44100, &[800; 4000]);
    write_wav(&two, 44100, &[-800; 4000]);
    write_wav(&three, 44100, &[300; 4000]);
    write_wav(&path_in(&dir, "album/01.wav"), 44100, &[100; 4000]);
    write_wav(&path_in(&dir, "album/disc2/02.wav"), 44100, &[-100; 4000]);
    let text = path_in(&dir, "nota.mp3");
    std::fs::write(&text, b"words, not sound").unwrap();
    let missing = path_in(&dir, "sumiu.flac");
    let read = |count: usize| {
        wait(&context, 20, "the files are read", || {
            pump(&context, 50);
            let tracks = player.tracks();
            tracks.len() == count && tracks.iter().all(|t| t.duration.is_some() || t.problem.is_some())
        })
    };

    // THE CHOOSER'S ANSWER
    // nothing chosen: nothing opens, the window stays as it was, the message on the screen stays
    ui.fila.say_left_out("antes");
    ui.chosen(Ok(files(&[]).upcast()));
    assert_eq!(player.len(), 0);
    assert_eq!(ui.fila.notice_text(), "antes");
    // the chooser closed without a choice: the same, and no complaint
    ui.chosen(Err(glib::Error::new(
        gtk::DialogError::Dismissed,
        "Dismissed by user",
    )));
    ui.chosen(Err(glib::Error::new(
        gtk::gio::IOErrorEnum::Cancelled,
        "Cancelled",
    )));
    assert_eq!(player.len(), 0);
    assert_eq!(ui.fila.notice_text(), "antes");
    // a chooser that could not be shown says so, and offers the other way
    ui.chosen(Err(glib::Error::new(gtk::gio::IOErrorEnum::Failed, "no portal")));
    assert!(
        ui.fila
            .notice_text()
            .contains("Arraste os arquivos para a janela"),
        "{}",
        ui.fila.notice_text()
    );

    // one file: it joins the Fila and plays
    ui.show(Page::Agora);
    ui.chosen(Ok(files(&[&one]).upcast()));
    wait_opened(&ui);
    assert_eq!(
        player.tracks().iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
        [one.clone()]
    );
    assert_eq!(player.current(), Some(0), "the first of what was chosen plays");
    assert_eq!(ui.current_page(), Page::Fila, "and the Fila shows it");
    assert_eq!(
        ui.fila.notice_text(),
        "",
        "nothing was left out: the old message goes"
    );
    read(1);

    // several: after the ones there, in the order chosen
    ui.chosen(Ok(files(&[&three, &two]).upcast()));
    wait_opened(&ui);
    assert_eq!(
        player.tracks().iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
        [one.clone(), three.clone(), two.clone()]
    );
    assert_eq!(
        player.current(),
        Some(1),
        "what plays is the first of the new ones"
    );
    read(3);

    // a folder: read down through its folders, in a stable order
    ui.chosen(Ok(files(&[&path_in(&dir, "album")]).upcast()));
    wait_opened(&ui);
    let names: Vec<String> = player.tracks()[3..]
        .iter()
        .map(|t| t.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["01.wav", "02.wav"]);
    read(5);

    // a file that does not play: it is queued, and the window says what happened in plain words
    ui.chosen(Ok(files(&[&text]).upcast()));
    wait_opened(&ui);
    read(6);
    pump(&context, 700);
    let said = ui.fila.notice_text();
    assert!(
        said.contains("nota") && said.contains("Não é um arquivo de som nem de vídeo."),
        "{said}"
    );
    assert!(!said.contains("stream"), "not GStreamer's sentence: {said}");

    // a mix: a file, a folder, one that is gone, and an address that is not on this computer
    let before = player.len();
    let mix = files(&[&three, &path_in(&dir, "album"), &missing]);
    mix.append(&gtk::gio::File::for_uri("https://exemplo.invalid/musica.mp3"));
    ui.chosen(Ok(mix.upcast()));
    wait_opened(&ui);
    assert_eq!(player.len(), before + 3, "the file and the folder's two");
    let said = ui.fila.notice_text();
    assert!(
        said.contains("1 arquivo ficou de fora") && said.contains("sumiu.flac"),
        "{said}"
    );
    assert!(
        said.contains("1 item não está neste computador e ficou de fora."),
        "the address is said, and nothing was fetched: {said}"
    );
    read(before + 3);
    // only an address from elsewhere: nothing opens, and it is said
    ui.fila.say_left_out("antes");
    ui.chosen(Ok({
        let only = gtk::gio::ListStore::new::<gtk::gio::File>();
        only.append(&gtk::gio::File::for_uri("smb://servidor/pasta/a.flac"));
        only.upcast()
    }));
    wait_opened(&ui);
    assert_eq!(player.len(), before + 3);
    assert!(ui.fila.notice_text().contains("não está neste computador"));

    // THE DROP, through the signal of the window's own drop target
    let target = drop_target(&ui.window);
    let count = player.len();
    ui.show(Page::Agora);
    ui.fila.say_left_out("antes");
    // an empty drop and one that is not files: refused, the window as it was
    // (the toolkit has no empty list: an empty drop is a value of the right kind with nothing in it)
    let empty = glib::Value::from_type(gtk::gdk::FileList::static_type());
    assert!(!drop_on(&target, &empty));
    assert!(!drop_on(&target, &"a text dragged from somewhere".to_value()));
    assert!(!drop_on(&target, &gtk::gdk::RGBA::RED.to_value()));
    assert_eq!(player.len(), count);
    assert_eq!(ui.fila.notice_text(), "antes");
    assert_eq!(ui.current_page(), Page::Agora);
    // files and a folder: taken, queued after the rest, the first one plays
    let dropped = gtk::gdk::FileList::from_array(&[
        gtk::gio::File::for_path(&one),
        gtk::gio::File::for_path(path_in(&dir, "album/disc2")),
    ]);
    assert!(drop_on(&target, &dropped.to_value()));
    wait_opened(&ui);
    assert_eq!(player.len(), count + 2);
    assert_eq!(player.tracks()[count].path, one);
    assert_eq!(player.current(), Some(count));
    assert_eq!(ui.current_page(), Page::Fila);
    assert_eq!(ui.fila.notice_text(), "");
    read(count + 2);
    // something that is not a file in the list (an address from elsewhere) is left out and said
    let mixed = gtk::gdk::FileList::from_array(&[
        gtk::gio::File::for_path(&two),
        gtk::gio::File::for_uri("https://exemplo.invalid/b.mp3"),
    ]);
    assert!(drop_on(&target, &mixed.to_value()));
    wait_opened(&ui);
    assert_eq!(player.len(), count + 3);
    assert!(ui.fila.notice_text().contains("1 item não está neste computador"));
    read(count + 3);
    // the files of the person were only read
    assert_eq!(std::fs::read(&text).unwrap(), b"words, not sound");

    // THE CHOOSER ITSELF: it opens on this display with its title, and closing it is a choice of nothing
    ui.fila.say_left_out("antes");
    ui.choose(false);
    wait(&context, 20, "the chooser opens", || {
        pump(&context, 100);
        gtk::Window::list_toplevels()
            .iter()
            .filter_map(|w| w.downcast_ref::<gtk::Window>())
            .any(|w| w.title().as_deref() == Some("Abrir arquivos"))
    });
    for window in gtk::Window::list_toplevels() {
        if let Some(window) = window.downcast_ref::<gtk::Window>()
            && window.title().as_deref() == Some("Abrir arquivos")
        {
            window.close();
        }
    }
    pump(&context, 800);
    assert_eq!(player.len(), count + 3, "closed without a choice");
    assert_eq!(ui.fila.notice_text(), "antes");
    ui.window.destroy();
}
