//! The control bar of the window: repeat, shuffle, ten seconds, full screen with music, the small window,
//! and what a screen reader is told of each (in the three languages). On the private display; no sound
//! leaves the process. One test function: GTK lives in one thread, and this binary has one display.

mod common;
mod names;
mod widgets;

use std::path::Path;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::{Player, Repeat, State},
    ui::{Page, Ui},
};
use names::*;

/// The words of a catalogue, msgid to msgstr, as the file spells them.
fn catalogue(lang: &str) -> std::collections::HashMap<String, String> {
    let po = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../po")
        .join(format!("{lang}.po"));
    let text = std::fs::read_to_string(po).unwrap();
    let mut map = std::collections::HashMap::new();
    let mut id = None;
    let unquote = |rest: &str| rest.trim().trim_matches('"').replace("\\n", "\n");
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("msgid ") {
            id = Some(unquote(rest));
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

#[test]
fn the_bar_has_its_controls_in_order_and_each_does_what_it_says() {
    setup();
    // the test backend of the toolkit keeps what each widget says to a screen reader
    unsafe {
        std::env::set_var("GTK_A11Y", "test");
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
        std::env::set_var("GSETTINGS_BACKEND", "memory");
    }
    let broadway = Broadway::start(74);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let locale = temp();
    compile_catalogues(locale.path());
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let work = temp();
    let tracks: Vec<_> = (0..3)
        .map(|n| {
            let path = path_in(&work, &format!("faixa{n}.wav"));
            write_wav(&path, 44100, &vec![600 * (n as i16 + 1); 44100 * 30]);
            path
        })
        .collect();

    for lang in ["pt_BR", "en", "es"] {
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        let catalogue = (lang != "pt_BR").then(|| catalogue(lang));
        let say = |word: &str| match &catalogue {
            Some(map) => map
                .get(word)
                .unwrap_or_else(|| panic!("{lang}: {word:?} is not in the catalogue"))
                .clone(),
            None => word.to_owned(),
        };
        let (sink, _capture) = sink();
        let player = Player::new(sink).unwrap();
        let ui = Ui::new(&app, &player, &Look::new(true));
        ui.window.set_default_size(1100, 700);
        ui.window.present();
        pump(&context, 600);
        ui.open_paths(&tracks, true);
        wait_opened(&ui);
        wait(&context, 20, "the files are read", || {
            pump(&context, 50);
            player.tracks().iter().all(|t| t.duration.is_some()) && player.state() == State::Playing
        });
        ui.show(Page::Fila);
        pump(&context, 400);

        // the layout of the middle, in order, and each control is named
        let order = [
            (&ui.bar.repeat, "Repetir: desligado"),
            (&ui.bar.back, "Voltar 10 segundos"),
            (&ui.bar.previous, "Faixa anterior"),
            (&ui.bar.play, "Pausar"),
            (&ui.bar.next, "Próxima faixa"),
            (&ui.bar.forward, "Avançar 10 segundos"),
            (&ui.bar.shuffle, "Aleatório: desligado"),
        ];
        let middle: Vec<gtk::Widget> = {
            let mut found = Vec::new();
            let mut child = ui.bar.transport.root.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                found.push(c);
            }
            found
        };
        assert_eq!(middle.len(), 7, "{lang}");
        for (at, (button, word)) in order.iter().enumerate() {
            assert_eq!(
                middle[at],
                *button.upcast_ref::<gtk::Widget>(),
                "{lang}: place {at}"
            );
            assert!(has_label(*button, &say(word)), "{lang}: {word:?}");
            assert!(button.is_mapped(), "{lang}: {word:?} is on the screen");
        }
        for (widget, word) in [
            (ui.bar.fullscreen.upcast_ref::<gtk::Widget>(), "Tela cheia"),
            (ui.bar.mini.upcast_ref(), "Janela pequena"),
        ] {
            assert!(has_label(widget, &say(word)), "{lang}: {word:?}");
            assert!(widget.is_mapped());
        }
        // in the shared mode nothing of the mode is on the bar: no list, and the Sinal dot is not shown
        assert!(!ui.bar.signal.is_visible(), "{lang}: no dot in the shared mode");
        assert!(!ui.bar.signal.is_mapped(), "{lang}");
        assert_centred(&ui.bar, lang);

        // repeat: one button, three states, each click the next; the name says the state
        assert_eq!(player.repeat(), Repeat::Off);
        ui.bar.repeat.emit_clicked();
        assert_eq!(player.repeat(), Repeat::Queue);
        assert!(has_label(&ui.bar.repeat, &say("Repetir: a Fila")), "{lang}");
        assert!(ui.bar.repeat.has_css_class("ligado"));
        ui.bar.repeat.emit_clicked();
        assert_eq!(player.repeat(), Repeat::Track);
        assert!(has_label(&ui.bar.repeat, &say("Repetir: a faixa")), "{lang}");
        ui.bar.repeat.emit_clicked();
        assert_eq!(player.repeat(), Repeat::Off);
        assert!(has_label(&ui.bar.repeat, &say("Repetir: desligado")), "{lang}");
        assert!(!ui.bar.repeat.has_css_class("ligado"));
        // shuffle: on and off, the Fila shown as it was
        let shown: Vec<String> = player.tracks().iter().map(|t| t.title.clone()).collect();
        ui.bar.shuffle.emit_clicked();
        assert!(player.shuffle());
        assert!(has_label(&ui.bar.shuffle, &say("Aleatório: ligado")), "{lang}");
        assert_eq!(
            shown,
            player
                .tracks()
                .iter()
                .map(|t| t.title.clone())
                .collect::<Vec<_>>()
        );
        ui.bar.shuffle.emit_clicked();
        assert!(!player.shuffle());
        assert!(has_label(&ui.bar.shuffle, &say("Aleatório: desligado")), "{lang}");
        // a change made on the bus (or by another bar) shows in this one
        player.set_repeat(Repeat::Track);
        player.set_shuffle(true);
        assert!(
            has_label(&ui.bar.repeat, &say("Repetir: a faixa"))
                && has_label(&ui.video.bar.repeat, &say("Repetir: a faixa"))
        );
        assert!(
            has_label(&ui.bar.shuffle, &say("Aleatório: ligado"))
                && has_label(&ui.video.bar.shuffle, &say("Aleatório: ligado"))
        );
        player.set_repeat(Repeat::Off);
        player.set_shuffle(false);

        // ten seconds, by the buttons and by the keyboard's action, never past the ends
        // in a pause: a song that plays goes on by as long as the machine takes to come back here
        player.pause();
        pump(&context, 300);
        player.seek(5_000_000_000);
        pump(&context, 400);
        let at = |ns: u64| (player.position().unwrap().abs_diff(ns)) < 500_000_000;
        ui.bar.forward.emit_clicked();
        pump(&context, 400);
        assert!(at(15_000_000_000), "{lang}: forward: {:?}", player.position());
        ui.bar.back.emit_clicked();
        pump(&context, 400);
        assert!(at(5_000_000_000), "{lang}: back: {:?}", player.position());
        ui.bar.back.emit_clicked();
        ui.bar.back.emit_clicked();
        pump(&context, 400);
        assert!(at(0), "{lang}: not before the start: {:?}", player.position());
        gtk::prelude::WidgetExt::activate_action(&ui.window, "win.forward-10", None).unwrap();
        pump(&context, 400);
        assert!(
            at(10_000_000_000),
            "{lang}: the action of the keyboard: {:?}",
            player.position()
        );
        gtk::prelude::WidgetExt::activate_action(&ui.window, "win.back-10", None).unwrap();
        pump(&context, 400);
        assert!(at(0), "{lang}");
        assert_eq!(app.accels_for_action("win.forward-10"), ["<Alt>Right"]);
        assert_eq!(app.accels_for_action("win.back-10"), ["<Alt>Left"]);
        player.play();

        // full screen with music: "Reproduzindo agora" fills the monitor, with the bar; out by the button,
        // Esc and the keyboard
        ui.bar.fullscreen.emit_clicked();
        pump(&context, 600);
        assert_eq!(
            ui.current_page(),
            Page::Agora,
            "{lang}: from the Fila the page that fills the monitor"
        );
        assert!(ui.wants_fullscreen());
        assert!(!ui.header_shown(), "only the page and the bar stay");
        assert!(ui.bar.root.is_mapped(), "{lang}: and the bar is there");
        assert!(
            has_label(&ui.bar.fullscreen, &say("Sair da tela cheia")),
            "{lang}"
        );
        ui.bar.fullscreen.emit_clicked();
        pump(&context, 400);
        assert!(!ui.wants_fullscreen());
        assert_eq!(ui.current_page(), Page::Agora, "the page stays");
        let none = gtk::gdk::ModifierType::empty();
        ui.press_key(gtk::gdk::Key::F11, none);
        pump(&context, 400);
        assert!(ui.wants_fullscreen(), "F11 enters");
        ui.press_key(gtk::gdk::Key::Escape, none);
        pump(&context, 400);
        assert!(!ui.wants_fullscreen(), "Esc leaves");
        assert!(ui.header_shown());
        ui.press_key(gtk::gdk::Key::f, none);
        assert!(ui.wants_fullscreen(), "F enters");
        ui.show(Page::Fila);
        pump(&context, 400);
        assert!(!ui.wants_fullscreen(), "going to another page leaves full screen");

        // the small window: the big one goes, the sound goes on; the way back and the closing bring it back
        ui.bar.mini.emit_clicked();
        pump(&context, 600);
        assert!(ui.is_mini() && !ui.window.is_visible(), "{lang}");
        assert_eq!(player.state(), State::Playing, "the sound goes on");
        assert!(ui.mini.window.is_mapped());
        assert_eq!(ui.mini.window.title().as_deref(), Some("faixa0"));
        assert!(
            !ui.mini.controls_shown(),
            "the controls come when the pointer is on the window"
        );
        let controllers = ui.mini.window.child().unwrap().observe_controllers();
        let motion = (0..controllers.n_items())
            .filter_map(|n| controllers.item(n))
            .find_map(|c| c.downcast::<gtk::EventControllerMotion>().ok())
            .expect("the window listens to the pointer");
        motion.emit_by_name::<()>("enter", &[&10.0f64, &10.0f64]);
        assert!(ui.mini.controls_shown(), "{lang}: the pointer is on it");
        motion.emit_by_name::<()>("leave", &[]);
        assert!(!ui.mini.controls_shown());
        // its controls are the middle ones, named and working
        assert!(has_label(&ui.mini.transport.play, &say("Pausar")), "{lang}");
        ui.mini.transport.next.emit_clicked();
        pump(&context, 400);
        assert_eq!(player.current(), Some(1));
        assert_eq!(
            ui.mini.window.title().as_deref(),
            Some("faixa1"),
            "it follows the track"
        );
        assert!(has_label(&ui.mini.back, &say("Voltar à janela grande")), "{lang}");
        ui.mini.back.emit_clicked();
        pump(&context, 600);
        assert!(!ui.is_mini() && ui.window.is_visible(), "the big window is back");
        assert_eq!(player.state(), State::Playing);
        // what asks for the window of the program (the bus's Raise) finds the big one
        ui.bar.mini.emit_clicked();
        pump(&context, 400);
        ui.present();
        pump(&context, 400);
        assert!(!ui.is_mini() && ui.window.is_visible());
        // closing the small window closes the program, as the big one's does: it does not bring the big
        // window back
        ui.bar.mini.emit_clicked();
        pump(&context, 400);
        ui.mini.window.close();
        pump(&context, 600);
        assert!(
            !ui.is_mini() && !ui.window.is_visible(),
            "{lang}: closing the small window leaves no window of the program"
        );

        // nothing in the bar or in the small window is left with no name
        let missing = nameless(&ui.window);
        assert!(missing.is_empty(), "{lang}: {missing:#?}");
        ui.mini.window.destroy();
        ui.window.destroy();
        pump(&context, 300);
    }
}
