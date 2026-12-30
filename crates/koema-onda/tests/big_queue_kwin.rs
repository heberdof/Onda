//! How long the window stands still when many tracks enter the Fila at once, on a KWin of the test's own, with no screen,
//! which draws at its own pace as a real one does. It only measures: there is nothing to pass.
//!
//! By hand, on a computer that has `kwin_wayland`, once for each number of tracks:
//!
//! ```sh
//! ONDA_SONGS=20000 cargo test --offline --locked -p koema-onda --test big_queue_kwin -- --ignored --nocapture
//! ```

mod common;
mod kwin;
mod widgets;

use std::{
    cell::Cell,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use common::*;
use gtk::{gdk_pixbuf, gio, prelude::*};
use gtk4 as gtk;
use koema_onda::{
    cover,
    indexer::Indexer,
    library::{Kept, Song},
    look::Look,
    player::Player,
    probe::Info,
    shelf::Order,
    track::Track,
    ui::{Page, Ui},
};
use widgets::*;

/// How long `begin` takes, and the longest turn of the window in the four seconds after it.
fn turns(what: &str, begin: impl FnOnce()) {
    let context = glib::MainContext::default();
    let start = Instant::now();
    begin();
    let itself = start.elapsed();
    // a turn that waits for something is not a turn that is busy: with nothing to do, it returns at once
    let (after, mut longest, mut all) = (Instant::now(), Duration::ZERO, itself);
    while after.elapsed() < Duration::from_secs(4) {
        let turn = Instant::now();
        if context.iteration(false) {
            longest = longest.max(turn.elapsed());
            all += turn.elapsed();
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let [itself, longest, all] = [itself, longest, all].map(|time| time.as_millis());
    println!("{what}: {itself} ms at once, then {longest} ms in the longest turn, {all} ms in all");
}

/// How long after `begin` the window is painted with what is `there`, and the longest turn until then.
fn painted(ui: &Ui, what: &str, begin: impl FnOnce(), there: impl Fn() -> bool) {
    let paints = Rc::new(Cell::new(0));
    let counts = paints.clone();
    let clock = ui.window.frame_clock().unwrap();
    let id = clock.connect_after_paint(move |_| counts.set(counts.get() + 1));
    let begun = Instant::now();
    begin();
    let mut longest = begun.elapsed();
    let (mut ready, mut before) = (false, 0);
    while !ready || paints.get() == before {
        assert!(begun.elapsed() < Duration::from_secs(120), "{what}");
        let turn = Instant::now();
        if glib::MainContext::default().iteration(false) {
            longest = longest.max(turn.elapsed());
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
        if !ready && there() {
            (ready, before) = (true, paints.get());
        }
    }
    let all = begun.elapsed().as_millis();
    clock.disconnect(id);
    println!(
        "{what}: painted after {all} ms, {} ms in the longest turn",
        longest.as_millis()
    );
}

/// Onda on a KWin of the test's own. What is dropped first is what depends on the other.
fn window() -> (kwin::Kwin, Bus, Ui, Player) {
    let (kwin, bus, ui, player, _) = window_and_hand();
    (kwin, bus, ui, player)
}

fn window_and_hand() -> (kwin::Kwin, Bus, Ui, Player, kwin::Mouse) {
    setup();
    let bus = Bus::start("kwin");
    let (kwin, socket) = kwin::start(&bus);
    gtk::init().expect("GTK starts on the KWin of the test");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gio::Cancellable>).ok();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    pump(&glib::MainContext::default(), 1500);
    let hand = kwin::Mouse::new(&socket);
    (kwin, bus, ui, player, hand)
}

fn songs() -> usize {
    std::env::var("ONDA_SONGS").map_or(2000, |songs| songs.parse().unwrap())
}

/// How long a turn takes while a list is scrolled down and back.
fn scrolled(place: &gtk::Adjustment) {
    let end = place.upper() - place.page_size();
    let page = place.page_size();
    // a page each time, as a wheel turned fast; and all of the list in a hundred steps, as its bar is dragged
    for (what, step, steps) in [("by pages", page, 100), ("by its bar", end / 100.0, 100)] {
        for (way, sign) in [("down", 1.0), ("back", -1.0)] {
            by_steps(&format!("{what}, {way}"), steps, || {
                place.set_value(place.value() + sign * step)
            });
        }
    }
}

/// How long a turn takes in each of many steps.
fn by_steps(what: &str, steps: usize, mut step: impl FnMut()) {
    let mut took: Vec<_> = (0..steps)
        .map(|_| {
            let begun = Instant::now();
            step();
            let mut longest = begun.elapsed();
            let after = Instant::now();
            while after.elapsed() < Duration::from_millis(60) {
                let turn = Instant::now();
                if glib::MainContext::default().iteration(false) {
                    longest = longest.max(turn.elapsed());
                } else {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            longest
        })
        .collect();
    took.sort();
    let [middle, most] = [took[took.len() / 2], took[took.len() - 1]].map(|time| time.as_millis());
    println!("{what}: {middle} ms in the longest turn of a step, {most} ms in the worst step");
}

/// From a library that is there already, as when Onda opens, to its songs on the screen; then the wheel and the keys.
#[test]
#[ignore = "by hand: it needs kwin_wayland, and only measures"]
fn how_long_the_library_takes_to_open_and_to_scroll() {
    let (_kwin, _bus, ui, _player, mut hand) = window_and_hand();
    let (songs, dir) = (songs(), temp());
    let (music, data, home) = (
        path_in(&dir, "Música"),
        path_in(&dir, "data"),
        path_in(&dir, "home"),
    );
    std::fs::create_dir(&home).unwrap();
    for at in 0..songs {
        let album = music.join(format!("Disco {}", at / 13));
        if at % 13 == 0 {
            std::fs::create_dir_all(&album).unwrap();
        }
        std::fs::write(album.join(format!("{at:05}.flac")), at.to_string()).unwrap();
    }
    let read = move |path: &Path| {
        let at: usize = std::fs::read_to_string(path).unwrap().parse().unwrap();
        Ok(Info {
            title: format!("Faixa {:05}", at * 7919 % songs),
            artist: format!("Ártista {}", at / 100),
            album: format!("Álbum {}", at / 13),
            duration: Some(200_000_000_000),
            ..Info::default()
        })
    };
    let patience = Duration::from_secs(30);
    let folders = [music.clone()];
    let start = move |pace| Indexer::with_reading(&data, &home, &folders, patience, pace, read);
    let (begun, first) = (Instant::now(), start(None));
    while first.report().is_none() {
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(first);
    println!("{songs} songs read for the first time in {:?}", begun.elapsed());

    let page = ui.biblioteca.clone();
    let list = list_of(&ui.window, true);
    painted(
        &ui,
        &format!("a library of {songs} songs, opened with Onda"),
        || {
            ui.show(Page::Biblioteca);
            page.follow(Some(music), move || start(Some(Default::default())));
        },
        || lines_in(&list).iter().any(|line| line.is_mapped()),
    );
    assert_eq!(page.titles().len(), songs);
    turns("what comes after it", || ());
    ui.show(Page::Fila);
    pump(&glib::MainContext::default(), 1000);
    let shown = || lines_in(&list).iter().any(|line| line.is_mapped());
    painted(
        &ui,
        "the page, from another one",
        || ui.show(Page::Biblioteca),
        shown,
    );

    let place = card_of(&list).vadjustment();
    let card = card_of(&list).compute_bounds(&ui.window).unwrap();
    hand.go((card.x() + 200.0) as i32, (card.y() + 200.0) as i32);
    pump(&glib::MainContext::default(), 300);
    let mut moved = |what: &str, steps: usize, step: &mut dyn FnMut(&mut kwin::Mouse)| {
        let before = place.value();
        by_steps(what, steps, || step(&mut hand));
        pump(&glib::MainContext::default(), 700);
        println!("  from {before} to {} of {}", place.value(), place.upper());
        assert_ne!(place.value(), before, "{what}: the list went nowhere");
    };
    moved("the wheel, a step at a time", 100, &mut |hand| hand.wheel(1));
    moved("the wheel, turned fast", 100, &mut |hand| hand.wheel(10));
    moved("the wheel, back", 100, &mut |hand| hand.wheel(-10));
    list.scroll_to(0, gtk::ListScrollFlags::FOCUS, None);
    pump(&glib::MainContext::default(), 500);
    let [home, down, end, page_down] = [102, 108, 107, 109];
    moved("the arrow down", 100, &mut |hand| hand.key(down));
    moved("Page Down", 100, &mut |hand| hand.key(page_down));
    let mut to_the_end = false;
    moved("End and Home, in turns", 21, &mut |hand| {
        to_the_end = !to_the_end;
        hand.key(if to_the_end { end } else { home });
    });
    page.close();
}

#[test]
#[ignore = "by hand: it needs kwin_wayland, and only measures"]
fn how_long_the_window_stands_still() {
    let (_kwin, _bus, _ui, player) = window();
    let songs = songs();
    // read already, as the songs of a library are
    let track = |at: usize| Track {
        artist: format!("Artista {}", at % 300),
        album: format!("Disco {}", at % 900),
        duration: Some(200_000_000_000),
        read: true,
        ..Track::from_path(Path::new(&format!("/nowhere/Faixa {at:05}.flac")))
    };
    let tracks: Vec<_> = (0..songs).map(track).collect();
    turns(&format!("{songs} tracks enter"), || {
        player.append(tracks);
    });
    let id = player.tracks()[songs / 2].id;
    turns("one of them changes", || {
        player.update(id, |track| track.title.push('!'))
    });
    turns("they leave", || player.clear());
}

#[test]
#[ignore = "by hand: it needs kwin_wayland, and only measures"]
fn how_long_a_turn_takes_while_the_fila_scrolls() {
    let (_kwin, _bus, ui, player) = window();
    let songs = songs();
    // some thirteen songs for each album, each album with a cover of its own that nothing makes smaller
    let dir = temp();
    let covers: Vec<_> = (0..songs.div_ceil(13))
        .map(|album| {
            let mut seed = album as u32 + 1;
            let noise = std::iter::repeat_with(|| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            });
            let bytes = glib::Bytes::from_owned(noise.take(160 * 160 * 3).collect::<Vec<_>>());
            let rgb = gdk_pixbuf::Colorspace::Rgb;
            let picture = gdk_pixbuf::Pixbuf::from_bytes(&bytes, rgb, false, 8, 160, 160, 160 * 3);
            cover::keep(dir.path(), &picture.save_to_bufferv("png", &[]).unwrap(), "png").unwrap()
        })
        .collect();
    let track = |at: usize| Track {
        artist: format!("Artista {}", at / 13),
        album: format!("Disco {}", at / 13),
        duration: Some(200_000_000_000),
        cover: Some(covers[at / 13].clone()),
        read: true,
        ..Track::from_path(Path::new(&format!("/nowhere/Faixa {at:05}.flac")))
    };
    let tracks = (0..songs).map(track).collect();
    turns(&format!("{songs} tracks with covers enter"), || {
        player.append(tracks);
    });
    let place = fila_card(&ui.window).vadjustment();
    scrolled(&place);
}

#[test]
#[ignore = "by hand: it needs kwin_wayland, and only measures"]
fn how_long_the_window_stands_still_with_the_library() {
    let (_kwin, _bus, ui, _player) = window();
    let songs = songs();
    let song = |at: usize| Kept {
        id: (at as i64, 0),
        added: at as i64,
        song: Song {
            sound: format!("/nowhere/{at:05}.flac").into(),
            // as people's are: the order by title has nothing to do with the order of the files
            title: format!("Faixa {:05}", at * 7919 % songs),
            artist: format!("Ártista {}", at / 100),
            album: format!("Álbum {}", at / 13),
            duration: Some(200_000_000_000),
            ..Song::default()
        },
    };
    let first = |many: usize| (0..many).map(song).collect::<Vec<_>>();
    let page = ui.biblioteca.clone();
    page.show(first(3));
    turns("the page is shown", || ui.show(Page::Biblioteca));
    for more in [100, 500, 2000] {
        page.show(first(songs - more));
        pump(&glib::MainContext::default(), 3000);
        turns(
            &format!("the last {more} of {songs} songs come, each in its place"),
            || page.show(first(songs)),
        );
        page.show(Vec::new());
        pump(&glib::MainContext::default(), 1000);
    }
    turns(&format!("{songs} songs come at once"), || page.show(first(songs)));
    ui.show(Page::Fila);
    turns("the page is shown again", || ui.show(Page::Biblioteca));
    turns("by artist", || page.sort_by(Order::Artist));
    turns("by title", || page.sort_by(Order::Title));
    let away = |away: bool| {
        let mut songs = first(songs);
        songs.iter_mut().for_each(|kept| kept.song.away = away);
        songs
    };
    turns("the disk they are on goes away", || page.show(away(true)));
    turns("and comes back", || page.show(away(false)));
    let list = list_of(&ui.window, true);
    scrolled(&card_of(&list).vadjustment());
    turns("one is played: the Fila is swapped", || {
        list.emit_by_name::<()>("activate", &[&10u32])
    });
    turns("and the Fila is shown", || ui.show(Page::Fila));
}

/// With a card of NVIDIA the first of these stands still for some 0.4 s, and only that one: the driver compiles a
/// program for the card, which GTK asks for the first time that a part of the window is drawn again. The driver keeps it
/// on the disk, but a test begins with an empty folder. `__GL_SHADER_DISK_CACHE_PATH=<a folder>` keeps it between runs.
#[test]
#[ignore = "by hand: it needs kwin_wayland, and only measures"]
fn how_long_the_window_stands_still_when_the_fila_is_emptied() {
    let (_kwin, _bus, ui, player) = window();
    let dir = temp();
    let tone = path_in(&dir, "a.wav");
    write_wav(&tone, 44100, &vec![300; 44100 * 30]);
    let cover = path_in(&dir, "capa.png");
    let pixels = glib::Bytes::from_owned([200u8, 40, 90].repeat(600 * 600));
    gdk_pixbuf::Pixbuf::from_bytes(&pixels, gdk_pixbuf::Colorspace::Rgb, false, 8, 600, 600, 1800)
        .savev(&cover, "png", &[])
        .unwrap();
    let context = glib::MainContext::default();
    for (what, plays, covered) in [
        ("5 tracks, nothing played", false, false),
        ("5 tracks, nothing played, again", false, false),
        ("5 tracks, one plays", true, false),
        ("5 tracks, one plays, again", true, false),
        ("5 tracks, one plays with its cover", true, true),
    ] {
        let track = Track {
            cover: covered.then(|| cover.clone()),
            duration: Some(30_000_000_000),
            read: true,
            ..Track::from_path(&tone)
        };
        player.append(vec![track; 5]);
        if plays {
            player.play();
        }
        pump(&context, 4000);
        let start = Instant::now();
        player.clear();
        println!("{what}: {:?} at once", start.elapsed());
        while start.elapsed() < Duration::from_secs(3) {
            let turn = Instant::now();
            context.iteration(false);
            if turn.elapsed() > Duration::from_millis(15) {
                println!("   {:?} into it, a turn of {:?}", turn - start, turn.elapsed());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    drop(ui);
}
