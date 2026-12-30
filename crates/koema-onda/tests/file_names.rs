//! A song is opened by any name its file has: through a folder and back, with letters an address writes in
//! another way, by a link to it.

mod common;

use std::{
    io::Write,
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
    path::PathBuf,
    time::Duration,
};

use common::*;
use gio::prelude::*;
use koema_onda::{opener::Opener, player::Player};

#[test]
fn a_song_plays_by_every_name_its_file_has() {
    setup();
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let dir = temp();
            let song = path_in(&dir, "som.wav");
            write_wav(&song, 44_100, &[900; 22_050]);
            std::fs::create_dir(path_in(&dir, "pasta")).unwrap();
            for name in [
                "Canção nº 1 – 100% nova.wav",
                "o que? #2 & [3] + a;b.wav",
                "%2E%2E.wav",
            ] {
                std::fs::copy(&song, path_in(&dir, name)).unwrap();
            }
            std::os::unix::fs::symlink(&song, path_in(&dir, "atalho.wav")).unwrap();
            // a name from another computer, which is no text in this one
            let foreign = path_in(&dir, "").join(std::ffi::OsStr::from_bytes(b"can\xe7\xe3o.wav"));
            std::fs::copy(&song, &foreign).unwrap();
            let folder = dir.path().display();
            let mut names: Vec<PathBuf> = [
                "pasta/../som.wav",
                "./som.wav",
                "pasta//..//som.wav",
                "Canção nº 1 – 100% nova.wav",
                "o que? #2 & [3] + a;b.wav",
                "%2E%2E.wav",
                "atalho.wav",
            ]
            .iter()
            .map(|name| path_in(&dir, name))
            .collect();
            names.push(foreign);
            // as another program gives it (`OpenUri`), and as it is written after the name of the program
            let given = glib::filename_from_uri(&format!("file://{folder}/pasta/../som.wav"));
            names.push(given.unwrap().0);
            let typed = gio::File::for_commandline_arg_and_cwd("pasta/../som.wav", dir.path());
            names.push(typed.path().unwrap());
            // a list in a folder, which names a song of the one above
            let list = path_in(&dir, "pasta/lista.m3u");
            std::fs::write(&list, "../som.wav\n").unwrap();
            names.push(list);
            for name in names {
                let (sink, sound) = sink();
                let player = Player::new(sink).unwrap();
                let opener = Opener::new(&player, &path_in(&dir, "cache"), |_| {});
                open(&opener, std::slice::from_ref(&name));
                player.play();
                wait(&context, 60, "the file is read and played", || {
                    player.tracks()[0].failure.is_some()
                        || (player.tracks()[0].read && sound.frames() > 20_000)
                });
                assert_eq!(player.tracks()[0].failure, None, "{}", name.display());
            }
        })
        .unwrap();
}

#[test]
fn what_is_no_file_does_not_enter_the_fila_nor_stop_the_window() {
    setup();
    // whoever reads a pipe that nobody writes to waits for good, and so would this test
    let (done, end) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if end.recv_timeout(Duration::from_secs(120)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            let _ = writeln!(std::io::stderr(), "a pipe stopped the window, or the reader");
            std::process::abort();
        }
    });
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let dir = temp();
            let folder = path_in(&dir, "disco");
            std::fs::create_dir(&folder).unwrap();
            write_wav(&folder.join("01.wav"), 44_100, &[900; 22_050]);
            for pipe in ["02.wav", "03.mp3", "01.lrc", "cover.jpg"] {
                let made = std::process::Command::new("mkfifo")
                    .arg(folder.join(pipe))
                    .status();
                assert!(made.unwrap().success());
            }
            std::os::unix::fs::symlink(folder.join("02.wav"), folder.join("04.wav")).unwrap();
            std::os::unix::fs::symlink(folder.join("01.wav"), folder.join("05.wav")).unwrap();
            let (channel, _writer) = std::io::pipe().unwrap();
            let channel = PathBuf::from(format!("/proc/self/fd/{}", channel.as_raw_fd()));
            for (paths, songs) in [
                (vec![folder.clone()], vec!["01.wav", "05.wav"]),
                (vec![folder.join("02.wav")], vec![]),
                (vec![folder.join("04.wav"), folder.join("01.wav")], vec!["01.wav"]),
                (vec![channel, "/dev/null".into()], vec![]),
            ] {
                let (sink, sound) = sink();
                let player = Player::new(sink).unwrap();
                let opener = Opener::new(&player, &path_in(&dir, "cache"), |_| {});
                let said = open(&opener, &paths).said;
                let names: Vec<_> = player.tracks().iter().map(|track| track.path.clone()).collect();
                let songs: Vec<_> = songs.iter().map(|song| folder.join(song)).collect();
                assert_eq!(names, songs, "{paths:?}");
                assert!(said.contains("(não é som)"), "{said}");
                player.play();
                wait(&context, 30, "the files are read and played", || {
                    player.tracks().iter().all(|track| track.read) && (songs.is_empty() || sound.frames() > 0)
                });
            }
        })
        .unwrap();
    drop(done);
}
