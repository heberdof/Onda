//! What a screen reader is told by the window: every control has a name, the names are in the language
//! in use, and the Fila says how many tracks it holds and which one plays. Read from the accessible
//! properties that GTK keeps for each widget (`names`), as the screen reader of the real desktop is not
//! run here: Orca is not run, and neither is the AT-SPI backend, which the private display does not offer.

mod common;
mod names;
mod widgets;

use std::{collections::HashMap, path::Path};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::{Player, State},
    ui::{Page, Ui},
};
use names::*;
use onda_exclusivo::{Kind, Listed};
use widgets::*;

/// msgid to msgstr of a catalogue, as the file spells them.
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
            // the plural form is what the many are told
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

/// The widget of the window whose hint is `tip`.
fn by_tip(ui: &Ui, tip: &str) -> gtk::Widget {
    all_widgets(&ui.window)
        .into_iter()
        .find(|w| w.tooltip_text().as_deref() == Some(tip))
        .unwrap_or_else(|| panic!("no widget with the hint {tip:?}"))
}

#[test]
fn every_control_has_a_name_in_the_language_in_use_and_the_fila_says_what_it_holds() {
    setup();
    // the test backend of the toolkit keeps what each widget says to a screen reader
    unsafe {
        std::env::set_var("GTK_A11Y", "test");
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    let broadway = Broadway::start(73);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    assert_eq!(
        gtk::gdk::Display::default().unwrap().type_().name(),
        "GdkBroadwayDisplay"
    );
    let locale = temp();
    compile_catalogues(locale.path());
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let work = temp();
    // two tracks long enough to be playing when the names are read, and one that does not play
    let (one, two) = (path_in(&work, "um.wav"), path_in(&work, "dois.wav"));
    write_wav(&one, 44100, &vec![600; 44100 * 20]);
    write_wav(&two, 44100, &vec![-600; 44100 * 20]);
    let bad = path_in(&work, "carta.mp3");
    std::fs::write(&bad, b"words, not sound").unwrap();

    for lang in ["pt_BR", "en", "es"] {
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        // the words of the language, from the catalogue's file (Portuguese is the words themselves)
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
        ui.window.set_default_size(1000, 700);
        ui.window.present();
        pump(&context, 700);

        // the check itself works: the right name is found, another is not, and a widget with none says so
        assert!(has_label(&ui.bar.volume, &say("Volume do Onda")), "{lang}");
        assert!(!has_label(&ui.bar.volume, "something else"));
        assert!(!is_labelled(&gtk::Box::new(gtk::Orientation::Vertical, 0)));

        // the search for a control with no name does find one: a button with only a picture
        let bare = gtk::Button::from_icon_name("media-skip-forward-symbolic");
        ui.fila.root.append(&bare);
        pump(&context, 300);
        assert_eq!(nameless(&ui.window).len(), 1, "{lang}: the bare button is found");
        ui.fila.root.remove(&bare);
        pump(&context, 300);

        // nothing queued: the empty page, its buttons and the bar are named
        let missing = nameless(&ui.window);
        assert!(missing.is_empty(), "{lang}, empty Fila: {missing:#?}");

        // queued: one plays, one does not
        ui.open_paths(&[one.clone(), two.clone(), bad.clone()], true);
        wait_opened(&ui);
        wait(&context, 20, "the files are read and one plays", || {
            pump(&context, 100);
            let tracks = player.tracks();
            tracks.len() == 3
                && tracks.iter().all(|t| t.duration.is_some() || t.problem.is_some())
                && player.state() == State::Playing
        });
        pump(&context, 800);
        let missing = nameless(&ui.window);
        assert!(missing.is_empty(), "{lang}, Fila: {missing:#?}");

        // the Fila says how many tracks it holds and which plays; each row says its own
        let counted = say("{} faixas").replace("{}", "3");
        let playing = say("Tocando agora: faixa {}, {}.")
            .replacen("{}", "1", 1)
            .replacen("{}", "um", 1);
        let list_name = format!(
            "{}. {playing}",
            say("Fila, {}.").replace("{}", &counted).trim_end_matches('.')
        );
        let rows: Vec<gtk::Widget> = fila_lines(&ui.window)
            .iter()
            .map(|line| line.parent().unwrap())
            .collect();
        assert_eq!((rows.len(), fila_length(&ui.window)), (3, 3), "{lang}");
        let list = rows[0].parent().unwrap();
        assert!(
            has_label(&list, &list_name),
            "{lang}: the list says {list_name:?}"
        );
        assert!(
            has_label(&rows[0], &format!("1. um, {}", say("tocando agora"))),
            "{lang}: the playing row says so"
        );
        assert!(
            has_label(&rows[1], "2. dois"),
            "{lang}: a row that waits says its place and title"
        );
        let why = say("Não toca: {}").replace("{}", &say("não é um arquivo de som nem de vídeo"));
        assert!(
            has_label(&rows[2], &format!("3. carta. {why}")),
            "{lang}: the row of the file that does not play says why, in plain words"
        );
        // what a row shows is in its name: its pieces are not read again, one by one
        for row in &rows {
            assert!(!is_selectable(row), "{lang}: a track is played, not selected");
            let pieces: Vec<gtk::Widget> = {
                let mut found = Vec::new();
                walk(row, &mut found);
                found.into_iter().filter(|w| w.is::<gtk::Label>()).collect()
            };
            assert!(pieces.len() >= 4, "{lang}: the number, title, line and duration");
            for piece in &pieces {
                assert!(
                    is_presentation(piece),
                    "{lang}: {:?} is read again",
                    piece.downcast_ref::<gtk::Label>().unwrap().text()
                );
            }
        }
        // the volume says how much, not the number behind the slider
        assert!(
            has_value_text(&ui.bar.volume, "100%"),
            "{lang}: the volume says its level"
        );
        // and the scrolling area around the list is the Fila
        let scroller = list.ancestor(gtk::ScrolledWindow::static_type()).unwrap();
        assert!(has_label(&scroller, &say("Fila")), "{lang}");

        // the controls of the bar, in the words of the language
        for (widget, word) in [
            (ui.bar.previous.upcast_ref::<gtk::Widget>(), "Faixa anterior"),
            (ui.bar.next.upcast_ref(), "Próxima faixa"),
            (ui.bar.play.upcast_ref(), "Pausar"),
            (ui.bar.position.upcast_ref(), "Posição na faixa"),
            (ui.bar.volume.upcast_ref(), "Volume do Onda"),
            // the output mode is chosen in the settings: each option is named
            (ui.settings.shared.upcast_ref(), "Modo compartilhado"),
            (ui.settings.exclusive.upcast_ref(), "Modo exclusivo"),
            (ui.bar.open_now.upcast_ref(), "Abrir Reproduzindo agora"),
        ] {
            assert!(
                has_label(widget, &say(word)),
                "{lang}: {word:?} is {:?}",
                say(word)
            );
        }
        assert!(
            has_label(
                &by_tip(&ui, &say("Recolher ou abrir a barra lateral")),
                &say("Recolher ou abrir a barra lateral")
            ),
            "{lang}"
        );
        // in another language the Portuguese names are gone
        if lang != "pt_BR" {
            assert!(!has_label(&ui.bar.volume, "Volume do Onda"), "{lang}");
            assert!(!has_label(&ui.bar.previous, "Faixa anterior"), "{lang}");
            assert!(!has_label(&list, "Fila, 3 faixas."), "{lang}");
        }

        // the Fila goes on to the next track while it plays: the names follow, with no rebuild of the list
        player.next();
        wait(&context, 10, "the second track plays", || {
            pump(&context, 100);
            player.current() == Some(1) && player.state() == State::Playing
        });
        pump(&context, 800);
        let second = say("Tocando agora: faixa {}, {}.")
            .replacen("{}", "2", 1)
            .replacen("{}", "dois", 1);
        let after = format!(
            "{}. {second}",
            say("Fila, {}.").replace("{}", &counted).trim_end_matches('.')
        );
        assert!(has_label(&list, &after), "{lang}: the list says the second plays");
        assert!(
            has_label(&rows[0], "1. um"),
            "{lang}: the first row no longer says it plays"
        );
        assert!(
            has_label(&rows[1], &format!("2. dois, {}", say("tocando agora"))),
            "{lang}: the second row says it plays"
        );
        player.previous();
        wait(&context, 10, "the first track plays again", || {
            pump(&context, 100);
            player.current() == Some(0) && player.state() == State::Playing
        });
        pump(&context, 500);

        // the technical sentence is kept apart: in the hint and in the description of the message, and in the
        // hint of the row of the file that does not play
        let technical = player.tracks()[2].problem.clone().expect("it does not play");
        let detail = say("Detalhe técnico: {}").replace("{}", &technical);
        let notice = all_widgets(&ui.window)
            .into_iter()
            .find(|w| w.has_css_class("mensagem") && !w.has_css_class("calma"))
            .expect("the message");
        assert_eq!(notice.tooltip_text().as_deref(), Some(detail.as_str()), "{lang}");
        assert!(
            has_description(&notice, &detail),
            "{lang}: the message's description"
        );
        let line = all_widgets(&ui.window)
            .into_iter()
            .find(|w| w.has_css_class("aviso-faixa"))
            .expect("the line of the file that does not play");
        // the line may be cut by the window: its hint has it whole, before the technical sentence
        let said = line.clone().downcast::<gtk::Label>().unwrap().text();
        assert!(
            said.starts_with(say("Não toca: {}").trim_end_matches("{}")),
            "{lang}: {said}"
        );
        let mut row = line.parent().unwrap();
        while !row.has_css_class("faixa") {
            row = row.parent().unwrap();
        }
        assert_eq!(
            row.tooltip_text(),
            Some(format!("{said}\n{detail}").into()),
            "{lang}"
        );
        // the row's name has the sentence: it is not read a second time
        let row = row.parent().unwrap();
        assert!(has_description(&row, &detail), "{lang}: the row's description");

        // the position says the time, not a number of seconds
        ui.bar.freeze();
        ui.bar.show_position(Some(83_000_000_000), Some(245_000_000_000));
        assert!(
            has_value_text(
                &ui.bar.position,
                &say("{} de {}")
                    .replacen("{}", "1:23", 1)
                    .replacen("{}", "4:05", 1)
            ),
            "{lang}: the slider says the time"
        );

        // "Reproduzindo agora" is named too
        ui.show(Page::Agora);
        pump(&context, 500);
        let missing = nameless(&ui.window);
        assert!(missing.is_empty(), "{lang}, Reproduzindo agora: {missing:#?}");

        // the settings page: the list, each device and the switch have names, and so has the way in
        player.set_device_lister(|| {
            vec![
                Listed {
                    name: "hw:CARD=Example,DEV=0".into(),
                    label: "DAC USB de exemplo".into(),
                    kind: Some(Kind::Usb),
                },
                Listed {
                    name: "hw:CARD=Desk,DEV=0".into(),
                    label: "Conversor de mesa de exemplo".into(),
                    kind: None,
                },
            ]
        });
        ui.show(Page::Settings);
        pump(&context, 700);
        let missing = nameless(&ui.window);
        assert!(missing.is_empty(), "{lang}, Configurações: {missing:#?}");
        let radios: Vec<gtk::CheckButton> = all_widgets(&ui.window)
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::CheckButton>().ok())
            .collect();
        // the two options of the output mode come first, then the devices
        assert_eq!(radios.len(), 4, "{lang}");
        assert!(has_label(&radios[0], &say("Modo compartilhado")), "{lang}");
        assert!(has_label(&radios[1], &say("Modo exclusivo")), "{lang}");
        let radios = radios[2..].to_vec();
        // the name of a device is what the sound library calls it, not a word of the program
        assert!(has_label(&radios[0], "DAC USB de exemplo"), "{lang}");
        assert!(has_label(&radios[1], "Conversor de mesa de exemplo"), "{lang}");
        assert!(
            has_description(&radios[0], &say("USB")),
            "{lang}: what kind the device is"
        );
        let group = radios[0].parent().unwrap();
        assert!(
            has_label(&group, &say("Aparelho do modo exclusivo")),
            "{lang}: the list is named"
        );
        assert!(
            has_label(&ui.settings.dop, &say("Este aparelho aceita DoP")),
            "{lang}"
        );
        assert!(
            has_description(
                &ui.settings.dop,
                &say("Escolha um aparelho acima para decidir sobre o DoP.")
            ),
            "{lang}: the switch says why it is off"
        );
        assert!(
            all_widgets(&ui.window)
                .iter()
                .any(|w| w.is::<gtk::ListBoxRow>() && has_label(w, &say("Configurações"))),
            "{lang}: the way in is named"
        );
        if lang != "pt_BR" {
            assert!(!has_label(&ui.settings.dop, "Este aparelho aceita DoP"), "{lang}");
        }
        ui.show(Page::Fila);
        pump(&context, 300);

        // paused, the Fila says so
        player.toggle();
        wait(&context, 10, "paused", || {
            pump(&context, 100);
            player.state() == State::Paused
        });
        pump(&context, 500);
        let paused = say("Em pausa: faixa {}, {}.")
            .replacen("{}", "1", 1)
            .replacen("{}", "um", 1);
        assert!(
            has_label(
                &list,
                &format!(
                    "{}. {paused}",
                    say("Fila, {}.").replace("{}", &counted).trim_end_matches('.')
                )
            ),
            "{lang}: paused"
        );
        assert!(
            has_label(&ui.bar.play, &say("Tocar")),
            "{lang}: the play button says Tocar when paused"
        );

        // under the title: how many tracks, and the minutes: "0 min" only when no time is known. First as the
        // files were read, then with the time of one track alone
        let tracks = player.tracks();
        let one = |seconds: u64| Some(Some(seconds * 1_000_000_000));
        for (known, minutes) in [
            (None, "1"),
            (one(59), "1"),
            (one(119), "1"),
            (one(120), "2"),
            (Some(None), "0"),
        ] {
            if let Some(known) = known {
                player.update(tracks[0].id, |track| track.duration = known);
                player.update(tracks[1].id, |track| track.duration = None);
            }
            ui.fila.refresh();
            let about = say("{} · {} min")
                .replacen("{}", &counted, 1)
                .replacen("{}", minutes, 1);
            assert!(
                all_widgets(&ui.window)
                    .iter()
                    .filter_map(|w| w.downcast_ref::<gtk::Label>())
                    .any(|label| label.text() == about),
                "{lang}, {known:?}: {about}"
            );
        }
        ui.window.destroy();
        pump(&context, 300);
    }
}
