//! A Fila the person clears is gone from the file, and not only from the list. The person's SQLite may leave what is
//! deleted readable in the file, and this machine's may not: here each opening begins with one that leaves it.

mod common;

use std::{fs, path::Path, rc::Rc};

use common::*;
use koema_onda::{
    keeper::Keeper,
    library::{KeptFila, Library},
    opener::Opener,
    player::Player,
    track::Track,
};
use rusqlite::{Connection, auto_extension, ffi};

unsafe extern "C" fn leaves_what_is_deleted(
    db: *mut ffi::sqlite3,
    error: *mut *mut std::ffi::c_char,
    _: *const ffi::sqlite3_api_routines,
) -> std::ffi::c_int {
    unsafe {
        auto_extension::init_auto_extension(db, error, |db| db.pragma_update(None, "secure_delete", false))
    }
}

const SONGS: usize = 120;

fn title(n: usize) -> String {
    format!("Song number {n:03} of the Fila")
}

/// A home whose library keeps a Fila of `SONGS` songs, closed.
fn kept() -> tempfile::TempDir {
    let home = temp();
    let tracks = (0..SONGS)
        .map(|n| Track {
            title: title(n),
            ..Track::from_path(Path::new(&format!("/music/{n}.flac")))
        })
        .collect();
    let fila = KeptFila {
        tracks,
        order: (0..SONGS).collect(),
        current: Some(0),
        position: 0,
    };
    Library::open(home.path()).unwrap().keep_fila(&fila, 1).unwrap();
    assert_eq!(readable(home.path()), SONGS, "they are there to be cleared");
    home
}

/// How many of the titles are in the bytes of the files beside the library and of its own, each read whole.
fn readable(home: &Path) -> usize {
    let bytes: Vec<u8> = fs::read_dir(home.join("onda"))
        .unwrap()
        .flat_map(|file| fs::read(file.unwrap().path()).unwrap())
        .collect();
    (0..SONGS)
        .filter(|&n| {
            let title = title(n);
            bytes.windows(title.len()).any(|at| at == title.as_bytes())
        })
        .count()
}

#[test]
fn no_song_of_a_cleared_fila_stays_readable_in_the_file() {
    setup();
    unsafe { auto_extension::register_auto_extension(leaves_what_is_deleted) }.unwrap();

    // what such a SQLite does by itself
    let home = kept();
    let db = Connection::open(home.path().join("onda/library.db")).unwrap();
    assert_eq!(db.execute("DELETE FROM fila", []).unwrap(), SONGS);
    drop(db);
    assert!(readable(home.path()) > SONGS / 2, "the fault is seen here");

    let home = kept();
    let context = glib::MainContext::new();
    let session = || {
        // as Onda does it: the Fila comes back, is cleared, and the keeper writes that as the window closes
        let player = Player::new(sink().0).unwrap();
        let opener = Rc::new(Opener::new(&player, &home.path().join("covers"), |_| {}));
        let keeper = Keeper::start(home.path(), &player, &opener);
        wait(&context, 20, "the Fila is back", || {
            player.tracks().len() == SONGS
        });
        player.clear();
        keeper.close();
        player.stop();
    };
    context.with_thread_default(session).unwrap();
    assert_eq!(readable(home.path()), 0);
    let kept = Library::open(home.path()).unwrap().fila().unwrap();
    assert_eq!(kept.tracks.len(), 0, "and it was cleared");
}
