//! The window with a video, drawn to PNG files through GTK on its private display, with a real video
//! made by the test (a moving test pattern and a tone, encoded here, decoded and shown by the program's
//! own player). No window opens on any real screen.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private
//! folder, which is removed at the end.

mod common;

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::Player,
    ui::{Page, Ui},
};

fn shoot(window: &gtk::ApplicationWindow, context: &glib::MainContext, path: &Path) {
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
    eprintln!("picture: {}", path.file_name().unwrap().to_string_lossy());
}

fn pictures_dir() -> PathBuf {
    match std::env::var_os("ONDA_PICTURES_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => barrier_root().join("pictures"),
    }
}

/// A 1280x720 test pattern that moves and says its own time, with a tone, in the first format this
/// machine can make.
fn make_pattern(dir: &Path) -> PathBuf {
    let source = "videotestsrc pattern=ball background-color=0xff102a4d foreground-color=0xffe9b98a num-buffers=300 ! video/x-raw,width=1280,height=720,framerate=10/1 ! timeoverlay halignment=left valignment=center font-desc=\"Sans 28\" shaded-background=true";
    for format in [VIDEO_FORMATS[1], VIDEO_FORMATS[0]] {
        let path = dir.join(format!("O rio que muda de lugar.{}", format.extension));
        if try_make_video_from(&path, format, 30.0, true, source).is_ok() {
            return path;
        }
    }
    panic!("no format to make a video in");
}

struct Scene {
    ui: Ui,
    context: glib::MainContext,
}

/// A window with the video playing in it, at `size`.
fn playing(app: &gtk::Application, look: &Look, size: (i32, i32), files: &[PathBuf], play: bool) -> Scene {
    let context = glib::MainContext::default();
    let (audio, _sound) = sink();
    let player = Player::new(audio).unwrap();
    let ui = Ui::new(app, &player, look);
    ui.window.set_default_size(size.0, size.1);
    ui.window.present();
    pump(&context, 500);
    ui.open_paths(files, play);
    wait_opened(&ui);
    wait(&context, 30, "the files are read", || {
        pump(&context, 50);
        player
            .tracks()
            .iter()
            .all(|t| t.duration.is_some() || t.problem.is_some())
    });
    Scene { ui, context }
}

/// The Fila with two songs and a video, the first song playing.
fn queue_scene(app: &gtk::Application, dir: &Path, clip: &Path) -> Scene {
    let (a, b) = (
        dir.join("Farol de Papel.wav"),
        dir.join("Ciranda do Fim da Tarde.wav"),
    );
    write_wav(&a, 44100, &vec![600; 44100 * 245]);
    write_wav(&b, 44100, &vec![-600; 44100 * 176]);
    let s = playing(
        app,
        &Look::new(true),
        (1280, 800),
        &[a, clip.to_owned(), b],
        false,
    );
    for (at, (artist, album)) in [
        ("Marina Calado", "Maré Mansa"),
        ("", ""),
        ("Tião do Cavaquinho", "Rua das Jabuticabeiras"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = s.ui.player.tracks()[at].id;
        s.ui.player.update(id, |t| {
            t.artist = artist.into();
            t.album = album.into();
        });
    }
    s.ui.player.play_index(0);
    pump(&s.context, 800);
    assert_eq!(s.ui.current_page(), Page::Fila);
    s
}

fn wait_for_the_picture(s: &Scene) {
    wait(&s.context, 30, "the video is on its page with a frame", || {
        pump(&s.context, 50);
        s.ui.current_page() == Page::Video && s.ui.video.picture_size().is_some()
    });
    // a few seconds into it, so that the progress is somewhere
    wait(&s.context, 30, "the video is a while into it", || {
        pump(&s.context, 50);
        s.ui.player.position().is_some_and(|p| p > 4_000_000_000)
    });
}

fn hide_the_controls(ui: &Ui) {
    ui.video.tick_at(Instant::now() + Duration::from_secs(4));
    assert!(!ui.video.controls_shown() && ui.video.pointer_hidden());
}

fn end(s: Scene) {
    s.ui.player.stop();
    s.ui.window.destroy();
    pump(&s.context, 200);
}

#[test]
fn the_video_window_is_drawn_in_its_states() {
    setup();
    let broadway = Broadway::start(38);
    broadway.use_in_this_process();
    // SAFETY: nothing else runs yet in this process.
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
        std::env::set_var("GSETTINGS_BACKEND", "memory");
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
    let clip = make_pattern(work.path());

    // in a window, with the controls and without them, in the dark and the light look
    for (dark, name) in [(true, "escuro"), (false, "claro")] {
        let mut look = Look::new(dark);
        look.motion_off = true;
        let s = playing(&app, &look, (1280, 800), &[clip.clone()], true);
        wait_for_the_picture(&s);
        s.ui.video.activity_at(Instant::now());
        assert!(s.ui.video.controls_shown());
        shoot(
            &s.ui.window,
            &s.context,
            &out.join(format!(
                "video-0{}-video-em-janela-com-controles-{name}.png",
                if dark { 1 } else { 3 }
            )),
        );
        if dark {
            hide_the_controls(&s.ui);
            shoot(
                &s.ui.window,
                &s.context,
                &out.join("video-02-video-em-janela-sem-controles-escuro.png"),
            );
        }
        end(s);
    }

    // full screen: only the frame (Broadway gives no real full screen: the window is the size of one)
    {
        let mut look = Look::new(true);
        look.motion_off = true; // the snapshot outside the screen does not advance a fade
        let s = playing(&app, &look, (1920, 1080), &[clip.clone()], true);
        wait_for_the_picture(&s);
        s.ui.video.activity_at(Instant::now());
        s.ui.set_fullscreen(true);
        assert!(s.ui.wants_fullscreen());
        shoot(
            &s.ui.window,
            &s.context,
            &out.join("video-04-video-tela-cheia-com-controles.png"),
        );
        hide_the_controls(&s.ui);
        shoot(
            &s.ui.window,
            &s.context,
            &out.join("video-05-video-tela-cheia-sem-controles.png"),
        );
        end(s);
    }

    // a Fila with music and a video in it
    {
        let s = queue_scene(&app, work.path(), &clip);
        shoot(
            &s.ui.window,
            &s.context,
            &out.join("video-06-fila-com-musica-e-video-escuro.png"),
        );
        end(s);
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
    for (lang, number, file, word) in [("en", 7, "ingles", "Queue"), ("es", 8, "espanhol", "Cola")] {
        // SAFETY: this test is the only one of the binary.
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        let s = queue_scene(&app, work.path(), &clip);
        let words = texts_of(&s.ui.window);
        assert!(
            words.iter().any(|w| w == word) && !words.iter().any(|w| w == "Fila"),
            "{lang}: {words:?}"
        );
        shoot(
            &s.ui.window,
            &s.context,
            &out.join(format!("video-0{number}-fila-com-video-{file}-escuro.png")),
        );
        end(s);
        // and the video page names its controls in the language, for the screen reader
        let s = playing(&app, &Look::new(true), (1280, 800), &[clip.clone()], true);
        wait_for_the_picture(&s);
        let said = if lang == "en" {
            "Full screen"
        } else {
            "Pantalla completa"
        };
        assert_eq!(s.ui.video.fullscreen.tooltip_text().as_deref(), Some(said));
        end(s);
    }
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
