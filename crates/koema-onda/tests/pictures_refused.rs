//! The question about the tracks the device does not take, and the Fila marked, drawn to PNG files
//! through GTK on a private display: the window and the marked Fila in both themes, the Fila after each
//! answer, the window in English and in Spanish and at larger text. No window on any real screen, no
//! sound.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private
//! folder, which is removed at the end.

mod common;

use std::path::{Path, PathBuf};

use common::{refused::*, *};
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, signal::Signal};

fn pictures_dir() -> PathBuf {
    match std::env::var_os("ONDA_PICTURES_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => barrier_root().join("pictures"),
    }
}

/// Draws `widget` as it is now to `path`.
fn shoot(widget: &impl IsA<gtk::Widget>, context: &glib::MainContext, path: &Path) {
    let widget = widget.as_ref();
    pump(context, 700);
    wait(context, 10, "the widget has a size", || {
        widget.width() > 0 && widget.height() > 0
    });
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let mut node = None;
    for _ in 0..10 {
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(
            snapshot.upcast_ref::<gtk::gdk::Snapshot>(),
            widget.width() as f64,
            widget.height() as f64,
        );
        node = snapshot.to_node();
        if node.is_some() {
            break;
        }
        pump(context, 300);
    }
    let renderer = gtk::gsk::CairoRenderer::new();
    renderer.realize(None::<&gtk::gdk::Surface>).unwrap();
    let texture = renderer.render_texture(&node.expect("the widget drew something"), None);
    texture.save_to_png(path).unwrap();
    renderer.unrealize();
    eprintln!("picture: {}", path.file_name().unwrap().to_string_lossy());
}

fn look(dark: bool, scale: f64) -> Look {
    let mut look = Look::new(dark);
    look.text_scale = scale;
    look
}

fn compile_catalogues(into: &Path) {
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    for lang in ["en", "es"] {
        let dir = into.join(lang).join("LC_MESSAGES");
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
}

fn finish(s: Scene) {
    s.player.stop();
    s.ui.window.destroy();
    pump(&s.context, 200);
}

#[test]
fn the_question_and_the_marked_fila_in_both_themes_after_each_answer_and_in_three_languages() {
    setup();
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    let broadway = Broadway::start(80);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let locale = temp();
    compile_catalogues(locale.path());
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let out = pictures_dir();
    std::fs::create_dir_all(&out).unwrap();

    // the window and the Fila marked behind it, then the Fila after "Pular estas", in both themes
    for (n, (dark, name)) in [(true, "escuro"), (false, "claro")].into_iter().enumerate() {
        let s = scene(&app, &look(dark, 1.0), (1280, 800));
        s.ask();
        let asking = s.ui.asking().expect("the question");
        shoot(
            &asking.window,
            &s.context,
            &out.join(format!("refused-{:02}-pergunta-{name}.png", 1 + n)),
        );
        shoot(
            &s.ui.window,
            &s.context,
            &out.join(format!("refused-{:02}-fila-marcada-{name}.png", 3 + n)),
        );
        asking.skip.emit_clicked();
        wait(&s.context, 30, "the track that can play is on the device", || {
            pump(&s.context, 50);
            s.player.current() == Some(6) && s.player.signal() != Signal::Off
        });
        s.ui.bar.show_position(Some(12_000_000_000), Some(30_000_000_000));
        shoot(
            &s.ui.window,
            &s.context,
            &out.join(format!("refused-{:02}-fila-depois-de-pular-{name}.png", 5 + n)),
        );
        finish(s);
    }
    // the Fila after "Tocar estas pelo modo compartilhado": the refused track plays, the Sinal is off
    for (n, (dark, name)) in [(true, "escuro"), (false, "claro")].into_iter().enumerate() {
        let s = scene(&app, &look(dark, 1.0), (1280, 800));
        s.ask();
        s.ui.asking().unwrap().shared.emit_clicked();
        wait(
            &s.context,
            30,
            "the refused track plays in the shared mode",
            || {
                pump(&s.context, 50);
                s.player.current() == Some(4) && s.shared.frames() > 2000
            },
        );
        s.ui.bar.show_position(Some(2_000_000_000), Some(6_000_000_000));
        shoot(
            &s.ui.window,
            &s.context,
            &out.join(format!(
                "refused-{:02}-fila-depois-do-compartilhado-{name}.png",
                7 + n
            )),
        );
        finish(s);
    }
    // the window in English and in Spanish, and at larger text
    for (n, lang, name) in [(9, "en", "ingles"), (10, "es", "espanhol")] {
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        let s = scene(&app, &look(true, 1.0), (1280, 800));
        s.ask();
        shoot(
            &s.ui.asking().unwrap().window,
            &s.context,
            &out.join(format!("refused-{n:02}-pergunta-{name}-escuro.png")),
        );
        s.ui.asking().unwrap().skip.emit_clicked();
        finish(s);
    }
    unsafe { std::env::set_var("LANGUAGE", "pt_BR") };
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    for (n, scale, name) in [(11, 1.25, "1-25"), (12, 1.5, "1-5")] {
        let s = scene(&app, &look(true, scale), (1280, 800));
        s.ask();
        shoot(
            &s.ui.asking().unwrap().window,
            &s.context,
            &out.join(format!("refused-{n:02}-pergunta-texto-{name}-escuro.png")),
        );
        s.ui.asking().unwrap().skip.emit_clicked();
        finish(s);
    }
}
