//! The question about the tracks the device does not take, on a small screen and with larger text: the size that a real
//! desktop gives it, with nothing left to scroll, and the keyboard from an answer to the other. On a KWin of the test's
//! own, with no screen.
//!
//! By hand, on a computer that has `kwin_wayland`:
//!
//! ```sh
//! cargo test --offline --locked -p koema-onda --test refused_window_kwin -- --ignored --nocapture
//! ```

mod common;
mod kwin;

use std::path::Path;

use common::{refused::scene, *};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use koema_onda::look::Look;

#[test]
#[ignore = "by hand: it needs kwin_wayland"]
fn the_question_fits_a_small_screen_with_larger_text_in_the_three_languages() {
    setup();
    let bus = Bus::start("kwin");
    let (_kwin, socket) = kwin::start(&bus);
    // SAFETY: before GTK starts
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    gtk::init().expect("GTK starts on the KWin of the test");
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gio::Cancellable>).ok();
    let locale = temp();
    let mut keys = kwin::Mouse::new(&socket);
    for lang in ["pt_BR", "en", "es"] {
        if lang != "pt_BR" {
            let into = locale.path().join(lang).join("LC_MESSAGES");
            std::fs::create_dir_all(&into).unwrap();
            let po = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../po/{lang}.po"));
            let mut made = std::process::Command::new("msgfmt");
            made.arg("-o").arg(into.join("koema-onda.mo")).arg(po);
            assert!(made.status().unwrap().success());
        }
        // SAFETY: nothing else reads it now
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        for scale in [1.0, 1.5] {
            let mut look = Look::new(true);
            look.text_scale = scale;
            // by the way of the program: it dresses the window after making it
            let s = scene(&app, &look, (1200, 700));
            s.ask();
            let asking = s.ui.asking().expect("the question");
            pump(&context, 600);
            let (width, height) = (asking.window.width(), asking.window.height());
            println!("{lang}, {scale}: {width}x{height}");
            // a screen of 1366 by 768, less a panel
            assert!(width > 0 && width <= 1366 && height > 0 && height <= 768 - 48);
            for button in [&asking.skip, &asking.shared] {
                let bounds = button.compute_bounds(&asking.window).unwrap();
                assert!(bounds.x() + bounds.width() <= width as f32, "{lang}, {scale}");
                assert!(bounds.y() + bounds.height() <= height as f32, "{lang}, {scale}");
            }
            let content = asking
                .window
                .child()
                .and_downcast::<gtk::ScrolledWindow>()
                .unwrap();
            let all = content.vadjustment();
            assert!(
                all.upper() <= all.page_size(),
                "{lang}, {scale}: nothing is left to scroll"
            );
            // the keyboard goes from an answer to the other, with no stop between them
            let focus = || GtkWindowExt::focus(&asking.window);
            assert_eq!(focus(), Some(asking.skip.clone().upcast()), "{lang}, {scale}");
            keys.key(15);
            pump(&context, 300);
            assert_eq!(focus(), Some(asking.shared.clone().upcast()), "{lang}, {scale}");
            asking.skip.emit_clicked();
            s.player.stop();
            s.ui.window.destroy();
            pump(&context, 200);
        }
    }
}
