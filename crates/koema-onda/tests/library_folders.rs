//! The folders of the library, put in and taken out with the window open. On a private display, no window on any real
//! screen, no sound. The folders are the test's own.

mod common;

use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    config::{self, SaveError},
    folders::{self, Refusal},
    indexer::{Indexer, NoFolder},
    look::Look,
    player::Player,
    probe::Info,
    ui::{NotAdded, Ui},
};

#[test]
fn a_folder_comes_and_goes_with_the_window_open() {
    setup();
    let broadway = Broadway::start(97);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let ui = Ui::new(&app, &Player::new(sink().0).unwrap(), &Look::new(true));
    let (page, context) = (&ui.biblioteca, glib::MainContext::default());

    let all = temp();
    let at = |path: &str| all.path().join(path);
    let (music, disk, settings) = (at("home/Music"), at("mnt/disk"), at("settings"));
    for folder in [&music, &disk.join("songs/Rio"), &at("mnt"), &settings] {
        fs::create_dir_all(folder).unwrap();
    }
    let songs = disk.join("songs");
    let tone = |path: PathBuf| make_tone(&path, FORMATS[0], 1.0, 440, "");
    let name = |name: &str| format!("{name}.{}", FORMATS[0].extension);
    tone(music.join(name("a")));
    tone(songs.join(name("b")));
    tone(songs.join("Rio").join(name("c")));
    fs::create_dir_all(settings.join("onda")).unwrap();
    let write = |folders: &[&PathBuf]| {
        fs::write(
            settings.join("onda/config.toml"),
            format!("[library]\nfolders = {folders:?}\n"),
        )
        .unwrap();
    };
    write(&[&music]);
    page.set_settings_home(&settings);
    let (data, home, list) = (at("data"), at("home"), settings.clone());
    page.follow(Some(music.clone()), move || folders::follow(&data, &home, &list));
    let until = |what: &str, titles: &[&str]| wait(&context, 30, what, || page.titles() == titles);
    let shown = || -> Vec<(PathBuf, usize, Option<NoFolder>)> {
        let shown = page.folders().unwrap().0.into_iter();
        shown.map(|one| (one.path, one.files, one.why)).collect()
    };
    let understood = |text: &str| {
        fs::write(settings.join("onda/config.toml"), text).unwrap();
        page.folders().unwrap().1
    };
    until("the first folder is read", &["a"]);
    assert_eq!(shown(), [(music.clone(), 1, None)]);

    // one outside the home, with nothing opened again
    context.block_on(page.add_folder(songs.clone())).unwrap();
    until("the folder that came is read", &["a", "b", "c"]);
    assert_eq!(shown(), [(music.clone(), 1, None), (songs.clone(), 2, None)]);
    assert_eq!(
        config::library_folders(&settings).unwrap().unwrap().list,
        [music.clone(), songs.clone()]
    );

    // one in it changes nothing
    let inner = songs.join("Rio");
    let refused = context.block_on(page.add_folder(inner.clone()));
    assert!(matches!(refused, Err(NotAdded::Refused(Refusal::Within(with))) if with == songs));
    assert_eq!(shown().len(), 2);

    // its disk goes and comes back
    let aside = at("aside");
    fs::rename(&disk, &aside).unwrap();
    wait(&context, 30, "the folder is told to be missing", || {
        shown()[1] == (songs.clone(), 2, Some(NoFolder::Missing))
    });
    assert_eq!(page.titles(), ["a", "b", "c"], "its songs stay");
    fs::rename(&aside, &disk).unwrap();
    wait(&context, 30, "the folder is told to be there", || {
        shown()[1] == (songs.clone(), 2, None)
    });

    // the folder of music may go too; the files stay
    assert_eq!(context.block_on(page.remove_folder(music.clone())).unwrap(), None);
    until("its songs left", &["b", "c"]);
    assert!(music.join(name("a")).is_file());
    // with the outer one in the list, the inner one goes and is still read
    write(&[&songs, &inner]);
    let still = context.block_on(page.remove_folder(inner)).unwrap();
    assert_eq!(still, Some(songs.clone()));
    // a song that comes tells that the folders were read again, and those of the inner one stayed
    tone(songs.join(name("d")));
    until("the new one is there", &["b", "c", "d"]);

    // a settings file that cannot be understood is left as it is, and the reading goes on as it was
    let file = settings.join("onda/config.toml");
    let good = fs::read_to_string(&file).unwrap();
    fs::write(&file, "this is not [toml").unwrap();
    let failed = context.block_on(page.remove_folder(songs.clone()));
    assert!(matches!(failed, Err(SaveError::Unreadable)));
    let failed = context.block_on(page.add_folder(at("mnt")));
    assert!(matches!(failed, Err(NotAdded::Save(SaveError::Unreadable))));
    assert_eq!(fs::read_to_string(&file).unwrap(), "this is not [toml");
    assert!(matches!(page.folders(), Err(SaveError::Unreadable)));
    // the page is told of one that is understood only in part
    assert!(understood(&format!("[library]\nfolders = [{songs:?}]")));
    assert!(!understood(&format!("[library]\nfolders = [{songs:?}, 3]")));
    assert_eq!(page.titles(), ["b", "c", "d"]);
    // a list never changed does not become a written one for a folder that is not in it
    fs::write(&file, "").unwrap();
    assert_eq!(context.block_on(page.remove_folder(songs.clone())).unwrap(), None);
    assert_eq!(fs::read_to_string(&file).unwrap(), "");
    fs::write(&file, good).unwrap();

    // and the last one
    context.block_on(page.remove_folder(songs)).unwrap();
    until("the library is empty", &[]);
    assert!(shown().is_empty());

    // one taken out while its files are read: the reading ends there
    let slow = at("slow");
    fs::create_dir(&slow).unwrap();
    for at in 0..60 {
        fs::write(slow.join(format!("{at}.mp3")), format!("{at}")).unwrap();
    }
    write(&[&slow]);
    let (data, home, list) = (at("data"), at("home"), settings.clone());
    let begun = Arc::new(AtomicUsize::new(0));
    let count = begun.clone();
    page.follow(None, move || {
        let (count, folders) = (count.clone(), folders::current(&list).unwrap().list);
        Indexer::with_reading(&data, &home, &folders, Duration::from_secs(30), None, move |_| {
            count.fetch_add(1, SeqCst);
            std::thread::sleep(Duration::from_millis(100));
            Ok(Info::default())
        })
    });
    wait(&context, 30, "it is being read", || begun.load(SeqCst) >= 3);
    context.block_on(page.remove_folder(slow)).unwrap();
    let read = begun.load(SeqCst);
    pump(&context, 2000);
    assert!(read < 30 && begun.load(SeqCst) == read, "{read}, {begun:?}");
    assert!(page.titles().is_empty());
    page.close();
}
