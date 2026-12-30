//! Which songs leave the library when the list of folders is not what Onda expects, on a system that names a folder of
//! music: the usual one. A process of its own, since the folders of the system are asked for only once.

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use common::*;
use koema_onda::{
    config, folders,
    indexer::{Indexer, NoFolder, Report},
    library::Library,
    probe::Info,
};

fn over(indexer: &Indexer) -> Report {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(report) = indexer.report() {
            assert!(report.problem.is_none(), "{report:?}");
            return report;
        }
        assert!(Instant::now() < end, "the reading ends");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn songs_leave_only_when_the_whole_list_is_understood() {
    setup();
    let home = barrier_root().join("home");
    let config = barrier_root().join("config");
    let (music, disk) = (home.join("Songs"), barrier_root().join("disk"));
    for folder in [&music, &disk, &config.join("onda")] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(config.join("user-dirs.dirs"), "XDG_MUSIC_DIR=\"$HOME/Songs\"\n").unwrap();
    assert_eq!(folders::of_the_system(), std::slice::from_ref(&music));
    fs::write(music.join("a.mp3"), "a").unwrap();
    fs::write(disk.join("b.mp3"), "b").unwrap();
    fs::write(home.join("c.mp3"), "c").unwrap();

    let data = temp();
    let settings = config.join("onda/config.toml");
    let songs = || {
        let songs = Library::open(data.path()).unwrap().songs().unwrap();
        let name = |sound: &Path| sound.file_name().unwrap().to_string_lossy().into_owned();
        let mut names: Vec<String> = songs.iter().map(|song| name(&song.sound)).collect();
        names.sort();
        names
    };
    let all: [PathBuf; 2] = [music.clone(), disk.clone()];
    // both in the library, then what the settings say
    let begin = || {
        let read = |_: &Path| Ok(Info::default());
        let patience = Duration::from_secs(60);
        over(&Indexer::with_reading(
            data.path(),
            &home,
            &all,
            patience,
            None,
            read,
        ));
        assert_eq!(songs(), ["a.mp3", "b.mp3"]);
    };
    let follow = || over(&folders::follow(data.path(), &home, &config));

    for not_understood in [
        "this is not [toml".to_owned(),
        "[library]\nfolders = \"/media/a\"".into(),
        "[library]\nfolders = [3]".into(),
        "[library]\nfolders = [\"\"]".into(),
        "[library]\nfolders = [{ path = \"/media/a\" }]".into(),
        format!("[library]\nfolders = [3, {music:?}]"),
    ] {
        begin();
        fs::write(&settings, &not_understood).unwrap();
        follow();
        assert_eq!(songs(), ["a.mp3", "b.mp3"], "{not_understood}");
    }

    // the settings are on a disk that is away
    fs::remove_file(&settings).unwrap();
    std::os::unix::fs::symlink(barrier_root().join("away/config.toml"), &settings).unwrap();
    follow();
    assert_eq!(songs(), ["a.mp3", "b.mp3"]);
    assert!(config::add_library_folder(&config, &all, &disk).is_err());
    assert!(settings.is_symlink());
    fs::remove_file(&settings).unwrap();

    // never changed: those of the system, and only those; and a list that is understood
    for (understood, left) in [
        ("".to_owned(), vec!["a.mp3"]),
        (format!("[library]\nfolders = [{disk:?}]"), vec!["b.mp3"]),
        ("[library]\nfolders = [\"~/Songs\"]".into(), vec!["a.mp3"]),
        ("[library]\nfolders = []".into(), vec![]),
    ] {
        begin();
        fs::write(&settings, &understood).unwrap();
        follow();
        assert_eq!(songs(), left, "{understood}");
    }

    // the whole home folder is refused by whatever words it is written
    for whole in ["~/", "~//", "~/.", "~/Songs/.."] {
        begin();
        fs::write(&settings, format!("[library]\nfolders = [{whole:?}]")).unwrap();
        let refused = follow().refused;
        assert!(
            matches!(refused[..], [(_, NoFolder::WholeHome)]),
            "{whole}: {refused:?}"
        );
        assert!(!songs().contains(&"c.mp3".to_owned()), "{whole}");
        let folder = &folders::current(&config).unwrap().list[0];
        assert_eq!(
            folders::check(&[], folder, &home),
            Err(folders::Refusal::WholeHome),
            "{whole}"
        );
    }
}
