//! The window, on a private display of GTK's own, drawn to PNG files through GTK, with a player state
//! made up for it. No window opens on any real screen.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private folder, which is removed at the end.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::Player,
    track::Track,
    ui::{Page, Ui},
};

/// A cover drawn by the test: a gradient, a sun and waves, in the colours of `seed`.
fn draw_cover(path: &Path, seed: usize) {
    let mut surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 400, 400).unwrap();
    let cr = gtk::cairo::Context::new(&surface).unwrap();
    let palettes = [
        ((0.03, 0.12, 0.25), (0.1, 0.35, 0.65), (0.92, 0.72, 0.5)),
        ((0.45, 0.3, 0.2), (0.85, 0.6, 0.35), (0.98, 0.9, 0.7)),
        ((0.15, 0.35, 0.3), (0.3, 0.6, 0.5), (0.95, 0.85, 0.55)),
    ];
    let (a, b, sun) = palettes[seed % 3];
    let gradient = gtk::cairo::LinearGradient::new(0.0, 0.0, 400.0, 400.0);
    gradient.add_color_stop_rgb(0.0, a.0, a.1, a.2);
    gradient.add_color_stop_rgb(1.0, b.0, b.1, b.2);
    cr.set_source(&gradient).unwrap();
    cr.paint().unwrap();
    cr.set_source_rgb(sun.0, sun.1, sun.2);
    cr.arc(200.0, 160.0 + seed as f64 * 6.0, 70.0, 0.0, std::f64::consts::TAU);
    cr.fill().unwrap();
    for wave in 0..3 {
        cr.set_source_rgba(a.0, a.1, a.2, 0.55);
        let base = 250.0 + wave as f64 * 40.0;
        cr.move_to(0.0, base);
        for x in (0..=400).step_by(20) {
            cr.line_to(
                x as f64,
                base + (x as f64 / 30.0 + wave as f64 + seed as f64).sin() * 12.0,
            );
        }
        cr.line_to(400.0, 400.0);
        cr.line_to(0.0, 400.0);
        cr.fill().unwrap();
    }
    drop(cr);
    surface.flush();
    let stride = surface.stride() as usize;
    let bytes = glib::Bytes::from_owned(surface.data().unwrap().to_vec());
    gtk::gdk::MemoryTexture::new(
        400,
        400,
        gtk::gdk::MemoryFormat::B8g8r8a8Premultiplied,
        &bytes,
        stride,
    )
    .save_to_png(path)
    .unwrap();
}

const SONGS: &[(&str, &str, &str, u64)] = &[
    ("Farol de Papel", "Marina Calado", "Maré Mansa", 245),
    ("Janela para o Mar", "Marina Calado", "Maré Mansa", 198),
    (
        "Ciranda do Fim da Tarde",
        "Tião do Cavaquinho",
        "Rua das Jabuticabeiras",
        176,
    ),
    ("Águas de Março", "Elis Regina", "", 211),
    ("Pedra e Brisa", "Orquestra Vale Verde", "Pedra e Brisa", 342),
    ("Caderno de Chuva", "Lia Sampaio", "Caderno de Chuva", 224),
    ("Varanda Azul", "Nuvem de Prata", "Varanda Azul", 267),
    ("Luz de Sábado", "Coletivo Rio Bonito", "Luz de Sábado", 305),
    ("Rua do Sino", "Marina Calado", "Maré Mansa", 187),
    ("Chá de Hortelã", "Lia Sampaio", "Caderno de Chuva", 201),
];

fn player_with_songs(dir: &Path, count: usize) -> Player {
    let (sink, _) = sink();
    let player = Player::new(sink).unwrap();
    let tracks = SONGS
        .iter()
        .take(count)
        .enumerate()
        .map(|(at, (title, artist, album, seconds))| {
            let cover = dir.join(format!("cover-{at}.png"));
            draw_cover(&cover, at);
            let mut track = Track::from_path(&PathBuf::from(format!("/music/{at:02}.flac")));
            track.title = title.to_string();
            track.artist = artist.to_string();
            track.album = album.to_string();
            track.duration = Some(seconds * 1_000_000_000);
            track.cover = Some(cover);
            track.format = "FLAC".into();
            track
        })
        .collect();
    player.append(tracks);
    player
}

/// Draws the window as it is now to `path`.
fn shoot(window: &gtk::ApplicationWindow, context: &glib::MainContext, path: &Path) {
    pump(context, 700);
    wait(context, 10, "the window has a size", || {
        window.width() > 0 && window.height() > 0
    });
    let paintable = gtk::WidgetPaintable::new(Some(window));
    // the first frame of a window may not be drawn yet: ask again a few times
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
    let texture = renderer.render_texture(&node, None);
    texture.save_to_png(path).unwrap();
    renderer.unrealize();
    eprintln!("picture: {}", path.file_name().unwrap().to_string_lossy());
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

fn pictures_dir() -> PathBuf {
    match std::env::var_os("ONDA_PICTURES_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => barrier_root().join("pictures"),
    }
}

struct Scene {
    ui: Ui,
    context: glib::MainContext,
}

fn scene(app: &gtk::Application, dir: &Path, look: &Look, size: (i32, i32)) -> Scene {
    scene_of(app, dir, look, size, SONGS.len())
}

fn scene_of(app: &gtk::Application, dir: &Path, look: &Look, size: (i32, i32), count: usize) -> Scene {
    let context = glib::MainContext::default();
    let player = player_with_songs(dir, count);
    let ui = Ui::new(app, &player, look);
    ui.bar.freeze();
    ui.window.set_default_size(size.0, size.1);
    ui.window.present();
    pump(&context, 500);
    Scene { ui, context }
}

#[test]
fn the_window_is_drawn_in_its_states() {
    setup();
    let broadway = Broadway::start(31);
    broadway.use_in_this_process();
    // a catalogue-free Portuguese, the language the words are written in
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
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let out = pictures_dir();
    std::fs::create_dir_all(&out).unwrap();
    let work = temp();

    for (dark, name) in [(true, "escuro"), (false, "claro")] {
        let look = Look::new(dark);
        let s = scene(&app, work.path(), &look, (1280, 800));
        s.ui.bar.show_state(koema_onda::player::State::Playing);
        s.ui.bar
            .show_position(Some(83_000_000_000), Some(245_000_000_000));
        s.ui.player.set_volume(0.8);
        assert_centred(&s.ui.bar, "wide window");
        shoot(
            &s.ui.window,
            &s.context,
            &out.join(format!("onda-e1-01-fila-{name}.png")),
        );
        s.ui.window.destroy();
        pump(&s.context, 200);
    }

    // the narrow window: the transport stays at the centre, and nothing in it vanishes
    for (dark, name) in [(true, "escuro"), (false, "claro")] {
        let s = scene(&app, work.path(), &Look::new(dark), (1000, 700));
        s.ui.bar.show_state(koema_onda::player::State::Playing);
        s.ui.bar
            .show_position(Some(83_000_000_000), Some(245_000_000_000));
        narrow_to(&s.ui.window, &s.context, 600);
        pump(&s.context, 400);
        assert_centred(&s.ui.bar, "narrow window");
        assert!(
            (s.ui.bar.volume.is_mapped() || s.ui.bar.volume_button.is_mapped())
                && s.ui.bar.fullscreen.is_mapped()
                && s.ui.bar.mini.is_mapped()
        );
        shoot(
            &s.ui.window,
            &s.context,
            &out.join(format!("onda-e1-02-janela-estreita-{name}.png")),
        );
        s.ui.window.destroy();
        pump(&s.context, 200);
    }

    // "Reproduzindo agora": no side bar, the cover at the left
    for (dark, name) in [(true, "escuro"), (false, "claro")] {
        let s = scene(&app, work.path(), &Look::new(dark), (1000, 700));
        s.ui.bar.show_state(koema_onda::player::State::Playing);
        s.ui.bar
            .show_position(Some(83_000_000_000), Some(245_000_000_000));
        s.ui.show(Page::Agora);
        pump(&s.context, 300);
        shoot(
            &s.ui.window,
            &s.context,
            &out.join(format!("onda-e1-03-reproduzindo-agora-{name}.png")),
        );
        s.ui.window.destroy();
        pump(&s.context, 200);
    }

    // a file that does not play, through the real way: it is opened, read, and the message says so
    {
        let s = scene_of(&app, work.path(), &Look::new(true), (1000, 700), 3);
        s.ui.bar
            .show_position(Some(83_000_000_000), Some(245_000_000_000));
        let bad = work.path().join("Pedra e Brisa (copia).mp3");
        std::fs::write(&bad, b"words and nothing else").unwrap();
        let clip = work.path().join("clip.mkv");
        std::fs::write(&clip, b"video").unwrap();
        s.ui.open_paths(&[bad, clip], false);
        wait(&s.context, 20, "the file is read", || {
            pump(&s.context, 100);
            s.ui.player.tracks().last().is_some_and(|t| t.problem.is_some())
        });
        pump(&s.context, 600);
        let said = s.ui.fila.notice_text();
        assert!(said.contains("Não toca:"), "{said}");
        shoot(
            &s.ui.window,
            &s.context,
            &out.join("onda-e1-04-arquivo-que-nao-toca-escuro.png"),
        );
        s.ui.window.destroy();
        pump(&s.context, 200);
    }

    // the words in English and in Spanish, from the catalogues compiled the way the package will
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    let locale = temp();
    for lang in ["en", "es"] {
        let dir = locale.path().join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            std::process::Command::new("msgfmt")
                .arg("-o")
                .arg(dir.join("koema-onda.mo"))
                .arg(po.join(format!("{lang}.po")))
                .status()
                .unwrap()
                .success()
        );
    }
    for (lang, number, word, file) in [("en", 5, "Queue", "ingles"), ("es", 6, "Cola", "espanhol")] {
        // SAFETY: this test is the only one of the binary and runs alone.
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        let s = scene(&app, work.path(), &Look::new(true), (1000, 700));
        s.ui.bar.show_state(koema_onda::player::State::Playing);
        s.ui.bar
            .show_position(Some(83_000_000_000), Some(245_000_000_000));
        let words = texts_of(&s.ui.window);
        assert!(words.iter().any(|w| w == word), "{lang}: {words:?}");
        assert!(
            !words.iter().any(|w| w == "Fila"),
            "{lang}: nothing left in Portuguese"
        );
        shoot(
            &s.ui.window,
            &s.context,
            &out.join(format!("onda-e1-0{number}-fila-{file}-escuro.png")),
        );
        s.ui.window.destroy();
        pump(&s.context, 200);
    }
    unsafe { std::env::set_var("LANGUAGE", "pt_BR") };
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));

    // nothing queued: the program's own icon is where the window shows it
    let (sink, _) = sink();
    let player = Player::new(sink).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.bar.freeze();
    ui.window.set_default_size(1280, 800);
    ui.window.present();
    shoot(
        &ui.window,
        &glib::MainContext::default(),
        &out.join("onda-e1-08-fila-vazia-com-o-icone.png"),
    );
    ui.window.destroy();
}
