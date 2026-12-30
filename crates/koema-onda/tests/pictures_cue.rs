//! The Fila with the songs of a cue sheet, drawn to PNG files through GTK on a private display of GTK's
//! own: the songs look like any other tracks. No window opens on any real screen.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private
//! folder, which is removed at the end.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::Player,
    ui::{Page, Ui},
};

/// The songs of the disc the picture shows: title, artist, length in seconds.
const SONGS: &[(&str, &str, u64)] = &[
    ("Águas de Março", "Elis Regina", 192),
    ("Farol de Papel", "Marina Calado", 225),
    ("Janela para o Mar", "Marina Calado", 178),
    ("Ciranda do Fim da Tarde", "Tião do Cavaquinho", 260),
];

fn draw(window: &gtk::ApplicationWindow, context: &glib::MainContext, path: &Path) {
    pump(context, 700);
    wait(context, 10, "the window has a size", || {
        window.width() > 0 && window.height() > 0
    });
    let paintable = gtk::WidgetPaintable::new(Some(window));
    let mut node = None;
    for _ in 0..10 {
        let (w, h) = (window.width(), window.height());
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(snapshot.upcast_ref::<gtk::gdk::Snapshot>(), w as f64, h as f64);
        node = snapshot.to_node();
        if node.is_some() {
            break;
        }
        pump(context, 300);
    }
    let node = node.expect("the window drew something");
    let renderer = gtk::gsk::CairoRenderer::new();
    renderer.realize(None::<&gtk::gdk::Surface>).unwrap();
    renderer.render_texture(&node, None).save_to_png(path).unwrap();
    renderer.unrealize();
}

fn texts_of(window: &gtk::ApplicationWindow) -> Vec<String> {
    fn walk(widget: &gtk::Widget, into: &mut Vec<String>) {
        if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            into.push(label.text().to_string());
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            walk(&c, into);
            child = c.next_sibling();
        }
    }
    let mut all = Vec::new();
    walk(window.upcast_ref(), &mut all);
    all
}

#[test]
fn the_songs_of_a_sheet_are_drawn_in_the_fila_like_any_other_tracks() {
    setup();
    let broadway = Broadway::start(33);
    broadway.use_in_this_process();
    // SAFETY: this test is the only one of the binary.
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    gtk::init().expect("GTK starts on the private display");
    assert_eq!(
        gtk::gdk::Display::default().unwrap().type_().name(),
        "GdkBroadwayDisplay",
        "not a real screen"
    );
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaCueTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let out = std::env::var_os("ONDA_PICTURES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| barrier_root().join("pictures"));
    std::fs::create_dir_all(&out).unwrap();
    let work = temp();

    // the disc: one file (a low rate keeps it small), and its sheet
    let rate = 4000u32;
    let total: u64 = SONGS.iter().map(|song| song.2).sum();
    let samples: Vec<i16> = (0..u64::from(rate) * total)
        .map(|at| ((at % 90) as i16 - 45) * 100)
        .collect();
    write_wav(&work.path().join("Maré Mansa.wav"), rate, &samples);
    let mut sheet =
        String::from("PERFORMER \"Marina Calado\"\nTITLE \"Maré Mansa\"\nFILE \"Maré Mansa.wav\" WAVE\n");
    let mut start = 0;
    for (at, (title, artist, seconds)) in SONGS.iter().enumerate() {
        sheet += &format!(
            "  TRACK {:02} AUDIO\n    TITLE \"{title}\"\n    PERFORMER \"{artist}\"\n    INDEX 01 {:02}:{:02}:00\n",
            at + 1,
            start / 60,
            start % 60
        );
        start += seconds;
    }
    std::fs::write(work.path().join("Maré Mansa.cue"), sheet).unwrap();
    // a sheet that cannot be played, for the sentence
    std::fs::write(
        work.path().join("Sem Som.cue"),
        "FILE \"Sem Som.flac\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n",
    )
    .unwrap();

    let context = glib::MainContext::default();
    let (sink, _) = sink();
    let player = Player::new(sink).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1280, 800);
    ui.window.present();
    pump(&context, 500);
    // opened the way a person does: the folder, and the sheet takes the place of the big file
    ui.open_paths(&[work.path().join("Maré Mansa.cue")], false);
    wait_opened(&ui);
    wait(&context, 30, "the songs are read", || {
        pump(&context, 100);
        let tracks = ui.player.tracks();
        tracks.len() == SONGS.len() && tracks.iter().all(|t| t.read)
    });
    ui.show(Page::Fila);
    // the bar is fed by nothing here: it reads what the player says of the song that is current
    ui.player.play_index(1);
    wait(&context, 20, "the second song plays", || {
        pump(&context, 50);
        ui.player.position().is_some_and(|p| p > 100_000_000)
    });
    ui.player.pause();
    ui.player.seek(83_000_000_000);
    pump(&context, 800);
    assert_eq!(
        ui.bar.total.text(),
        "3:45",
        "the bar shows the length of the song that is current"
    );
    assert_eq!(ui.bar.elapsed.text(), "1:23", "and its own place in it");
    assert_eq!(ui.player.current(), Some(1));
    let words = texts_of(&ui.window);
    for (title, artist, _) in SONGS {
        assert!(
            words.iter().any(|w| w == title),
            "{title} is in the Fila: {words:?}"
        );
        assert!(words.iter().any(|w| w == artist), "{artist} is in the Fila");
    }
    for length in ["3:12", "3:45", "2:58", "4:20"] {
        assert!(
            words.iter().any(|w| w == length),
            "{length}: each song shows its own length: {words:?}"
        );
    }
    draw(
        &ui.window,
        &context,
        &out.join("onda-cue-01-fila-com-as-musicas-do-disco.png"),
    );

    // the broken sheet: one sentence, and nothing more in the Fila
    ui.open_paths(&[work.path().join("Sem Som.cue")], false);
    wait_opened(&ui);
    pump(&context, 600);
    let said = ui.fila.notice_text();
    assert!(said.contains("Sem Som.cue"), "{said}");
    assert!(
        said.contains("o arquivo de som Sem Som.flac não está na pasta da folha"),
        "{said}"
    );
    assert_eq!(ui.player.tracks().len(), SONGS.len(), "nothing was added");
    draw(
        &ui.window,
        &context,
        &out.join("onda-cue-02-folha-com-defeito.png"),
    );
    ui.window.destroy();
}
