//! The question about the tracks the device does not take, on the screen: the tracks marked in the
//! Fila, the window with how many they are and the two answers, the safe answer with the focus, Escape
//! and closing as "Pular estas", the names a screen reader is told in the three languages, and the
//! window at larger text. A private display, no sound.

mod common;
mod names;
mod widgets;

use std::{collections::HashMap, path::Path};

use common::{refused::*, *};
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::{OnRefusal, State},
};
use names::*;
use widgets::*;

fn catalogue(lang: &str) -> HashMap<String, String> {
    let po = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../po")
        .join(format!("{lang}.po"));
    let text = std::fs::read_to_string(po).unwrap();
    let mut map = HashMap::new();
    let mut id = None;
    let unquote = |rest: &str| rest.trim().trim_matches('"').replace("\\n", "\n");
    let mut plural = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("msgid ") {
            id = Some(unquote(rest));
        } else if let Some(rest) = line.strip_prefix("msgid_plural ") {
            plural = Some(unquote(rest));
        } else if let Some(rest) = line.strip_prefix("msgstr[1] ") {
            if let Some(plural) = plural.take() {
                map.insert(plural, unquote(rest));
            }
        } else if let Some(rest) = line.strip_prefix("msgstr ")
            && let Some(id) = id.take()
        {
            map.insert(id, unquote(rest));
        }
    }
    map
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

fn look(scale: f64) -> Look {
    let mut look = Look::new(true);
    look.text_scale = scale;
    look
}

fn labels_of(widget: &impl IsA<gtk::Widget>) -> Vec<gtk::Label> {
    let mut all = Vec::new();
    walk(widget.upcast_ref(), &mut all);
    all.into_iter()
        .filter_map(|w| w.downcast::<gtk::Label>().ok())
        .collect()
}

fn presses_escape(window: &gtk::Window) -> bool {
    let controllers = window.observe_controllers();
    let escape = (0..controllers.n_items())
        .filter_map(|at| controllers.item(at))
        .filter_map(|c| c.downcast::<gtk::EventControllerKey>().ok())
        .next()
        .expect("the window listens to keys");
    escape.emit_by_name(
        "key-pressed",
        &[
            &glib::translate::IntoGlib::into_glib(gtk::gdk::Key::Escape),
            &0u32,
            &gtk::gdk::ModifierType::empty(),
        ],
    )
}

#[test]
fn the_question_the_marks_the_answers_the_names_and_larger_text() {
    setup();
    unsafe {
        std::env::set_var("GTK_A11Y", "test");
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    let broadway = Broadway::start(79);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let locale = temp();
    compile_catalogues(locale.path());
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();

    // ---- Escape is "Pular estas": the Fila goes on with the track it can play ----
    let s = scene(&app, &look(1.0), (1280, 800));
    s.ask();
    let asking = s.ui.asking().expect("the question");
    assert!(asking.window.is_visible() && asking.window.is_modal());
    assert_eq!(
        asking
            .window
            .transient_for()
            .as_ref()
            .map(|w| w.upcast_ref::<gtk::Window>()),
        Some(s.ui.window.upcast_ref::<gtk::Window>()),
        "a second window of the program, in front of the main one"
    );
    assert_eq!(
        gtk::prelude::GtkWindowExt::focus(&asking.window),
        Some(asking.skip.clone().upcast()),
        "the safe answer has the focus"
    );
    assert_eq!(asking.window.default_widget(), Some(asking.skip.clone().upcast()));
    let words = labels_of(&asking.window)
        .iter()
        .map(|l| l.text().to_string())
        .collect::<Vec<_>>();
    for expected in [
        "O aparelho não aceita 2 faixas desta Fila no modo exclusivo",
        "Varanda Azul · Nuvem de Prata",
        "Esta tem",
        "32 bits · 384 kHz · 2 canais",
        "O aparelho aceita",
        "até 24 bits · 192 kHz · 2 canais",
        "Esta resposta vale só para esta Fila.",
        "Pular estas",
        "Tocar estas pelo modo compartilhado",
    ] {
        assert!(words.iter().any(|w| w == expected), "{expected:?} in {words:#?}");
    }
    // nothing plays while it waits
    assert_eq!(s.player.state(), State::Stopped);
    assert_eq!(s.shared.frames(), 0);
    let before = s.device.0.lock().unwrap().len();
    pump(&s.context, 500);
    assert_eq!(
        s.device.0.lock().unwrap().len(),
        before,
        "and nothing more reached the device"
    );
    // the marks in the Fila, with the reasons
    let rows: Vec<gtk::Widget> = fila_lines(&s.ui.window)
        .iter()
        .map(|line| line.parent().unwrap())
        .collect();
    let reason = "Não toca no modo exclusivo: o arquivo é de 384 kHz e o aparelho aceita até 192 kHz";
    assert!(rows.len() >= 7);
    assert!(
        labels_of(&rows[4]).iter().any(|l| l.text() == reason),
        "{:?}",
        labels_of(&rows[4]).iter().map(|l| l.text()).collect::<Vec<_>>()
    );
    assert!(
        rows[4].has_css_class("faixa-recusada")
            || labels_of(&rows[4]).iter().any(|l| l.has_css_class("aviso-faixa"))
    );
    // names for the screen reader: the window, its answers, and the mark on the track
    assert!(has_label(
        &asking.window,
        "Pergunta: o que fazer com as faixas que o aparelho não aceita"
    ));
    for button in [&asking.skip, &asking.shared] {
        let label = button.label().map(|l| l.to_string()).unwrap_or_default();
        assert!(!label.is_empty(), "every answer is named by its words");
    }
    assert!(has_label(
        &rows[4],
        &format!("5. Varanda Azul Nuvem de Prata. {reason}")
    ));
    assert!(
        has_label(&rows[0], "1. Farol de Papel Marina Calado")
            || has_label(&rows[0], "1. Farol de Papel Marina Calado, em pausa")
    );
    assert!(presses_escape(&asking.window));
    pump(&s.context, 300);
    assert!(s.ui.asking().is_none(), "the window is gone");
    assert_eq!(
        s.player.refusal_answer(),
        Some(OnRefusal::Skip),
        "Escape is Pular estas"
    );
    wait(&s.context, 30, "Mapa de Estrelas plays on the device", || {
        pump(&s.context, 50);
        s.player.current() == Some(6) && s.player.signal() != koema_onda::signal::Signal::Off
    });
    assert_eq!(s.shared.frames(), 0, "nothing went through the mixing");
    s.player.stop();
    s.ui.window.destroy();
    pump(&s.context, 200);

    // ---- "Tocar estas pelo modo compartilhado": only they go through the mixing ----
    let s = scene(&app, &look(1.0), (1280, 800));
    s.ask();
    s.ui.asking().unwrap().shared.emit_clicked();
    wait(&s.context, 30, "Varanda Azul plays in the shared mode", || {
        pump(&s.context, 50);
        s.player.current() == Some(4) && s.shared.frames() > 2000
    });
    assert!(s.ui.asking().is_none());
    assert_eq!(s.player.signal(), koema_onda::signal::Signal::Off);
    assert!(
        s.ui.bar.signal_dot().has_css_class("ponto-apagado"),
        "the Sinal is off: the dot is dark"
    );
    assert_eq!(s.player.refusal_answer(), Some(OnRefusal::Shared));
    s.player.stop();
    s.ui.window.destroy();
    pump(&s.context, 200);

    // ---- larger text: the window stays whole ----
    for scale in [1.25, 1.5] {
        let s = scene(&app, &look(scale), (1280, 800));
        s.ask();
        let asking = s.ui.asking().expect("the question");
        pump(&s.context, 500);
        let (width, height) = (asking.window.width() as f32, asking.window.height() as f32);
        assert!(
            width > 0.0 && width <= 1280.0 && height > 0.0 && height <= 800.0,
            "{scale}: {width}x{height}"
        );
        // the title bar is the toolkit's: what is looked at is what the program put in the window
        for label in labels_of(&asking.window.child().expect("the content")) {
            assert_eq!(
                label.ellipsize(),
                gtk::pango::EllipsizeMode::None,
                "{scale}: {:?} is never cut with dots",
                label.text()
            );
            let bounds = label.compute_bounds(&asking.window).expect("bounds");
            let (needs, ..) = label.measure(gtk::Orientation::Horizontal, -1);
            assert!(
                bounds.width() + 1.0 >= needs as f32
                    && bounds.x() + bounds.width() <= width + 1.0
                    && bounds.y() + bounds.height() <= height + 1.0,
                "{scale}: {:?} fits in the window ({bounds:?}, needs {needs})",
                label.text()
            );
        }
        for button in [&asking.skip, &asking.shared] {
            let bounds = button.compute_bounds(&asking.window).expect("bounds");
            let (needs, ..) = button.measure(gtk::Orientation::Horizontal, -1);
            assert!(
                bounds.width() + 1.0 >= needs as f32 && bounds.x() + bounds.width() <= width + 1.0,
                "{scale}: the button {:?} fits ({bounds:?}, needs {needs})",
                button.label()
            );
        }
        asking.skip.emit_clicked();
        pump(&s.context, 200);
        s.player.stop();
        s.ui.window.destroy();
        pump(&s.context, 200);
    }

    // ---- the names in English and in Spanish ----
    for (lang, scale) in [("en", 1.0), ("es", 1.0), ("en", 1.5), ("es", 1.5)] {
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        let words = catalogue(lang);
        let say = |word: &str| {
            words
                .get(word)
                .unwrap_or_else(|| panic!("{lang}: {word:?}"))
                .clone()
        };
        let s = scene(&app, &look(scale), (1280, 800));
        s.ask();
        let asking = s.ui.asking().expect("the question");
        // a screen of 1366 by 768, less a panel
        let (width, height) = (asking.window.width(), asking.window.height());
        assert!(
            width <= 1366 && height <= 768 - 48,
            "{lang}, {scale}: {width}x{height}"
        );
        assert!(has_label(
            &asking.window,
            &say("Pergunta: o que fazer com as faixas que o aparelho não aceita")
        ));
        let labels: Vec<String> = labels_of(&asking.window)
            .iter()
            .map(|l| l.text().to_string())
            .collect();
        for word in [
            "O aparelho não aceita {} faixas desta Fila no modo exclusivo",
            "Esta resposta vale só para esta Fila.",
            "Esta tem",
        ] {
            let said = say(word).replace("{}", "2");
            assert!(labels.contains(&said), "{lang}: {said:?} in {labels:#?}");
        }
        let buttons: Vec<String> = [&asking.skip, &asking.shared]
            .iter()
            .filter_map(|b| b.label().map(|l| l.to_string()))
            .collect();
        assert_eq!(
            buttons,
            [say("Pular estas"), say("Tocar estas pelo modo compartilhado")],
            "{lang}"
        );
        asking.skip.emit_clicked();
        pump(&s.context, 200);
        s.player.stop();
        s.ui.window.destroy();
        pump(&s.context, 200);
    }
    unsafe { std::env::set_var("LANGUAGE", "pt_BR") };
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
}
