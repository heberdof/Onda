//! The library is free while Onda opens it and busy right when the Fila is read from it, as with the reading of the
//! folders in between. The connection of Onda tells each thing it begins to ask.

mod common;

use std::{
    cell::Cell,
    ffi::{CStr, c_char, c_int, c_uint, c_void},
    path::PathBuf,
    rc::Rc,
    sync::{Mutex, mpsc::channel},
    time::Duration,
};

use common::*;
use koema_onda::{
    keeper::Keeper,
    library::{KeptFila, Library},
    opener::Opener,
    player::Player,
    track::Track,
};
use rusqlite::{Connection, auto_extension, ffi};

const SECOND: u64 = 1_000_000_000;

/// The library that gets busy, until it did.
static BUSY: Mutex<Option<PathBuf>> = Mutex::new(None);
/// How many times the Fila was asked for.
static ASKED: Mutex<u32> = Mutex::new(0);

unsafe extern "C" fn asked(_: c_uint, _: *mut c_void, _: *mut c_void, what: *mut c_void) -> c_int {
    let what = unsafe { CStr::from_ptr(what.cast()) }.to_string_lossy();
    if what.contains("FROM fila ") {
        *ASKED.lock().unwrap() += 1;
        if let Some(path) = BUSY.lock().unwrap().take() {
            let (held, is_held) = channel();
            std::thread::spawn(move || {
                let other = Connection::open(path).unwrap();
                other.execute_batch("BEGIN EXCLUSIVE").unwrap();
                held.send(()).unwrap();
                // longer than one asking waits
                std::thread::sleep(Duration::from_secs(3));
            });
            is_held.recv().unwrap();
        }
    }
    0
}

unsafe extern "C" fn tells(
    db: *mut ffi::sqlite3,
    _: *mut *mut c_char,
    _: *const ffi::sqlite3_api_routines,
) -> c_int {
    unsafe {
        ffi::sqlite3_trace_v2(
            db,
            ffi::SQLITE_TRACE_STMT as c_uint,
            Some(asked),
            std::ptr::null_mut(),
        )
    }
}

#[test]
fn a_library_that_gets_busy_after_it_opened_still_gives_and_keeps_the_fila() {
    setup();
    let home = temp();
    let home = home.path();
    let tracks = ["a", "b", "new"].map(|name| {
        let path = home.join(format!("{name}.wav"));
        write_wav(&path, 8000, &vec![300; 8000 * 60]);
        Track {
            of_library: true,
            ..Track::from_path(&path)
        }
    });
    let [a, b, new] = tracks;
    let fila = KeptFila {
        tracks: vec![a, b],
        order: Vec::new(),
        current: Some(1),
        position: SECOND,
    };
    Library::open(home).unwrap().keep_fila(&fila, 1).unwrap();
    unsafe { auto_extension::register_auto_extension(tells).unwrap() };
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            *BUSY.lock().unwrap() = Some(home.join("onda/library.db"));
            let player = Player::new(sink().0).unwrap();
            let opener = Rc::new(Opener::new(&player, &home.join("covers"), |_| {}));
            let keeper = Keeper::start(home, &player, &opener);
            let over = Rc::new(Cell::new(false));
            let tells = over.clone();
            opener.after_the_kept(move || tells.set(true));
            wait(&context, 30, "the opening is over", || over.get());
            let asked = *ASKED.lock().unwrap();
            println!("the library opened, got busy, and the Fila was asked for {asked} times");
            player.append(vec![new]);
            pump(&context, 300);
            let shown: Vec<_> = player.tracks().into_iter().map(|track| track.title).collect();
            keeper.close();
            player.stop();
            let kept = Library::open(home).unwrap().fila().unwrap();
            let titles: Vec<_> = kept.tracks.iter().map(|track| &*track.title).collect();
            assert_eq!(titles, ["a", "b", "new"], "kept; asked for {asked} times");
            assert_eq!(shown, ["a", "b", "new"]);
            assert_eq!((kept.current, kept.position), (Some(1), SECOND));
            assert_eq!(asked, 2);
        })
        .unwrap();
}
