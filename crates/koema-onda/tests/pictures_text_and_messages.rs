//! Pictures of the window with larger text (1.25 and 1.5, dark and light), of the narrow window at 1.5,
//! and of the message for a file that does not play, once for each kind and once in English and in
//! Spanish. Drawn to PNG files through GTK on a private display, no window on any real screen.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private
//! folder, which is removed at the end.

mod common;
mod widgets;

use std::{os::unix::fs::PermissionsExt, path::Path};

use common::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, ui::Ui};
use widgets::*;

fn look(dark: bool, scale: f64) -> Look {
    let mut look = Look::new(dark);
    look.text_scale = scale;
    look
}

/// A window with the first songs queued, ready to be drawn.
fn scene(app: &gtk::Application, look: &Look, size: (i32, i32)) -> (Ui, glib::MainContext) {
    let context = glib::MainContext::default();
    let player = player_with_songs(4);
    let ui = Ui::new(app, &player, look);
    ui.bar.freeze();
    ui.window.set_default_size(size.0, size.1);
    ui.window.present();
    pump(&context, 500);
    ui.bar.show_position(Some(83_000_000_000), Some(245_000_000_000));
    (ui, context)
}

/// Opens `file` the way a person does, waits until it is read and draws what the window says.
fn failure_picture(app: &gtk::Application, file: &Path, name: &str, expect: &str) {
    let (ui, context) = scene(app, &Look::new(true), (1000, 600));
    ui.open_paths(&[file.to_owned()], false);
    wait_opened(&ui);
    wait(&context, 20, "the file is read", || {
        pump(&context, 100);
        ui.player.tracks().last().is_some_and(|t| t.problem.is_some())
    });
    pump(&context, 800);
    let said = ui.fila.notice_text();
    assert!(said.contains(expect), "{said}");
    shoot(&ui.window, &context, &pictures_dir().join(name));
    ui.window.destroy();
    pump(&context, 200);
}

#[test]
fn the_window_with_larger_text_and_the_messages_for_files_that_do_not_play() {
    setup();
    let broadway = Broadway::start(74);
    broadway.use_in_this_process();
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
    std::fs::create_dir_all(pictures_dir()).unwrap();
    let out = pictures_dir();

    // larger text, in the dark and in the light, at the usual width
    for (scale, number, size_name) in [(1.25, 1, "1-25"), (1.5, 3, "1-5")] {
        for (at, (dark, theme)) in [(true, "escuro"), (false, "claro")].into_iter().enumerate() {
            let (ui, context) = scene(&app, &look(dark, scale), (1000, 700));
            ui.fila.say("1 arquivo ficou de fora:\ncapa.jpg (não é som)");
            shoot(
                &ui.window,
                &context,
                &out.join(format!("0{}-texto-{size_name}-{theme}.png", number + at)),
            );
            ui.window.destroy();
            pump(&context, 200);
        }
    }
    // the narrow window with the largest text
    for (dark, theme, number) in [(true, "escuro", 5), (false, "claro", 6)] {
        let (ui, context) = scene(&app, &look(dark, 1.5), (1000, 700));
        narrow_to(&ui.window, &context, 600);
        pump(&context, 400);
        assert_centred(&ui.bar, "narrow window with the largest text");
        shoot(
            &ui.window,
            &context,
            &out.join(format!("0{number}-texto-1-5-janela-estreita-{theme}.png")),
        );
        ui.window.destroy();
        pump(&context, 200);
    }

    // the largest text with the side bar open (at this width it folds by itself, and a person can open it)
    {
        let (ui, context) = scene(&app, &look(true, 1.5), (1000, 700));
        ui.fold(false);
        shoot(
            &ui.window,
            &context,
            &out.join("13-texto-1-5-barra-lateral-aberta-escuro.png"),
        );
        ui.window.destroy();
        pump(&context, 200);
    }

    // the message for a file that does not play, once for each kind, in the language of the words
    let dir = temp();
    let text = path_in(&dir, "Carta para Ana.mp3");
    std::fs::write(&text, b"words, and nothing else, not sound").unwrap();
    failure_picture(
        &app,
        &text,
        "07-nao-e-som.png",
        "Não é um arquivo de som nem de vídeo.",
    );

    let locked = path_in(&dir, "Pedra e Brisa (copia).wav");
    write_wav(&locked, 44100, &[500; 4000]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    failure_picture(
        &app,
        &locked,
        "08-nao-da-para-ler.png",
        "Não foi possível ler o arquivo.",
    );
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();

    let broken = path_in(&dir, "Caderno de Chuva (quebrada).flac");
    let mut bytes = b"fLaC".to_vec();
    bytes.extend((0..4000u32).map(|n| (n.wrapping_mul(2654435761) >> 13) as u8));
    std::fs::write(&broken, bytes).unwrap();
    failure_picture(
        &app,
        &broken,
        "09-arquivo-danificado.png",
        "O arquivo está danificado ou incompleto.",
    );

    // the words in English and in Spanish, from the catalogues compiled the way the package will
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    let locale = temp();
    for lang in ["en", "es"] {
        let folder = locale.path().join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&folder).unwrap();
        assert!(
            std::process::Command::new("msgfmt")
                .arg("-o")
                .arg(folder.join("koema-onda.mo"))
                .arg(po.join(format!("{lang}.po")))
                .status()
                .unwrap()
                .success()
        );
    }
    for (lang, name, expect) in [
        (
            "en",
            "11-mensagem-em-ingles.png",
            "It is not a sound or video file.",
        ),
        (
            "es",
            "12-mensagem-em-espanhol.png",
            "No es un archivo de sonido ni de video.",
        ),
    ] {
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        failure_picture(&app, &text, name, expect);
    }
    unsafe { std::env::set_var("LANGUAGE", "pt_BR") };
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));

    // a format this computer cannot decode: the decoders of FLAC taken away, as on a computer with none
    // (last, because it changes what GStreamer can do in this process)
    let flac = path_in(&dir, "Janela para o Mar.flac");
    make_tone(
        &flac,
        FORMATS[0],
        0.3,
        440,
        "title=Janela para o Mar,artist=Marina Calado",
    );
    for feature in gst::Registry::get().features(gst::ElementFactory::static_type()) {
        if let Ok(factory) = feature.downcast::<gst::ElementFactory>()
            && ["flacdec", "avdec_flac"].contains(&factory.name().as_str())
        {
            factory.set_rank(gst::Rank::NONE);
        }
    }
    failure_picture(
        &app,
        &flac,
        "10-formato-sem-suporte.png",
        "Este computador não sabe tocar o formato",
    );
}
