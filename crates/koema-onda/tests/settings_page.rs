//! The settings page, "Som": the list of devices (invented ones here) with the chosen one marked, the
//! switch "Este aparelho aceita DoP" kept for each device, what is written to the settings file, what
//! happens while the exclusive mode is on, and what the page says when it cannot write. A private
//! display, a private folder for the settings file, devices of the test's own, no sound.

mod common;
mod widgets;

use std::{cell::Cell, rc::Rc};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    config::{self, Settings},
    look::Look,
    player::Player,
    ui::{Page, Ui},
};
use onda_exclusivo::{Kind, Listed};
use widgets::*;

const DAC: &str = "hw:CARD=Example,DEV=0";
const DESK: &str = "hw:CARD=Desk,DEV=0";
const HEADPHONES: &str = "hw:CARD=Board,DEV=0";

fn invented() -> Vec<Listed> {
    vec![
        Listed {
            name: DAC.into(),
            label: "DAC USB de exemplo".into(),
            kind: Some(Kind::Usb),
        },
        Listed {
            name: DESK.into(),
            label: "Conversor de mesa de exemplo".into(),
            kind: Some(Kind::Usb),
        },
        Listed {
            name: HEADPHONES.into(),
            label: "Saída do fone da placa de exemplo".into(),
            kind: None,
        },
    ]
}

struct Scene {
    context: glib::MainContext,
    player: Player,
    ui: Ui,
    home: tempfile::TempDir,
    asked: Rc<Cell<usize>>,
}

fn scene(listed: Vec<Listed>) -> Scene {
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let (sink, _) = sink();
    let player = Player::new(sink).unwrap();
    let home = temp();
    player.set_settings_home(home.path().to_path_buf());
    player.configure_exclusive(Settings::read(home.path()), None);
    let asked = Rc::new(Cell::new(0));
    let counted = asked.clone();
    player.set_device_lister(move || {
        counted.set(counted.get() + 1);
        listed.clone()
    });
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1280, 900);
    ui.window.present();
    pump(&context, 500);
    Scene {
        context,
        player,
        ui,
        home,
        asked,
    }
}

fn labels_in(widget: &gtk::Widget) -> Vec<gtk::Label> {
    let mut all = Vec::new();
    walk(widget, &mut all);
    all.iter()
        .filter_map(|w| w.downcast_ref::<gtk::Label>().cloned())
        .collect()
}

impl Drop for Scene {
    fn drop(&mut self) {
        // the next one has a window of its own
        self.ui.window.destroy();
        pump(&self.context, 200);
    }
}

impl Scene {
    /// The radio buttons of the list, in order.
    fn rows(&self) -> Vec<gtk::CheckButton> {
        let mut rows = Vec::new();
        let mut child = self.ui.settings.list.first_child();
        while let Some(c) = child {
            rows.extend(c.downcast_ref::<gtk::CheckButton>().cloned());
            child = c.next_sibling();
        }
        rows
    }

    /// The words of a row: its name and, when it has one, its second line.
    fn words(row: &gtk::CheckButton) -> Vec<String> {
        labels_in(row.upcast_ref())
            .iter()
            .filter(|l| l.is_visible())
            .map(|l| l.text().to_string())
            .collect()
    }

    fn pump(&self) {
        pump(&self.context, 300);
    }

    fn open_page(&self) {
        self.ui.show(Page::Settings);
        self.pump();
    }

    fn note(&self) -> String {
        labels_in(self.ui.settings.root.upcast_ref())
            .iter()
            .map(|l| l.text().to_string())
            .find(|t| t.contains("Ligue só se souber") || t.contains("Escolha um aparelho acima"))
            .expect("the note of the DoP row")
    }
}

fn the_page_lists_the_devices_marks_the_chosen_one_and_writes_what_is_chosen() {
    let s = scene(invented());
    // the list is asked for when the page is shown, and not before
    assert_eq!(s.asked.get(), 0, "nothing was listed by opening the window");
    assert_eq!(s.player.listings(), 0);
    // the person opens the settings; with no device chosen, asking there for the exclusive mode says
    // what is missing and leaves the mode shared
    s.ui.show(Page::Settings);
    s.pump();
    assert_eq!(s.ui.current_page(), Page::Settings);
    assert_eq!(s.asked.get(), 1);
    choose_exclusive(&s.ui);
    s.pump();
    assert!(s.ui.settings.shared.is_active() && !s.ui.settings.exclusive.is_active());
    assert!(s.ui.settings.message.text().contains("precisa de um aparelho"));
    assert_eq!(s.player.exclusive_button(), koema_onda::player::Button::Off);
    assert_eq!(s.player.outputs_built(), 0);

    // the list: three invented devices, none chosen, the switch has no device to speak of
    let rows = s.rows();
    assert_eq!(rows.len(), 3);
    assert_eq!(Scene::words(&rows[0]), ["DAC USB de exemplo", "USB"]);
    assert_eq!(Scene::words(&rows[2]), ["Saída do fone da placa de exemplo"]);
    assert!(rows.iter().all(|row| !row.is_active()));
    assert!(!s.ui.settings.empty.is_visible() && s.ui.settings.list.is_visible());
    assert!(!s.ui.settings.dop.is_sensitive() && !s.ui.settings.dop.is_active());
    assert!(s.note().contains("Escolha um aparelho acima"));

    // choosing writes the file and holds at once
    rows[1].set_active(true);
    s.pump();
    assert_eq!(Settings::read(s.home.path()).device.as_deref(), Some(DESK));
    assert_eq!(s.player.exclusive_device().as_deref(), Some(DESK));
    assert!(rows[1].is_active() && rows[1].has_css_class("aparelho-escolhido"));
    assert!(!rows[0].has_css_class("aparelho-escolhido"));
    assert!(s.ui.settings.dop.is_sensitive() && !s.ui.settings.dop.is_active());
    assert!(
        s.note()
            .starts_with("Conversor de mesa de exemplo. Ligue só se souber"),
        "the switch names the chosen device: {}",
        s.note()
    );
    assert!(
        !s.ui.settings.message.text().contains("precisa de um aparelho"),
        "the need for a device is answered by choosing one"
    );
    assert_eq!(
        s.player.exclusive_button(),
        koema_onda::player::Button::Off,
        "choosing does not turn it on"
    );

    // DoP for this device, and for each device on its own
    s.ui.settings.dop.set_active(true);
    s.pump();
    assert!(config::remembered_dop(s.home.path(), DESK) && Settings::read(s.home.path()).dop);
    rows[2].set_active(true);
    s.pump();
    assert!(!s.ui.settings.dop.is_active(), "a device never seen is off");
    assert!(
        config::remembered_dop(s.home.path(), DESK),
        "the first keeps its choice"
    );
    assert!(s.note().starts_with("Saída do fone da placa de exemplo."));
    rows[1].set_active(true);
    s.pump();
    assert!(s.ui.settings.dop.is_active(), "and comes back as it was left");
    assert!(Settings::read(s.home.path()).dop);

    // the list was not asked again by any of that
    assert_eq!(s.asked.get(), 1);
    // shown again, it is asked again (a device plugged in meanwhile appears)
    s.ui.show(Page::Fila);
    s.ui.show(Page::Settings);
    s.pump();
    assert_eq!(s.asked.get(), 2);
    assert!(s.rows()[1].is_active());
}

fn a_device_the_file_names_and_the_list_lacks_is_shown_as_not_found_and_is_never_dropped_from_the_file() {
    let s = scene(invented());
    // a name written by hand, as the ALSA file device of a test is
    s.player.choose_device("test_file").unwrap();
    s.open_page();
    let rows = s.rows();
    assert_eq!(rows.len(), 4, "the three listed and the one the file names");
    assert_eq!(Scene::words(&rows[3]), ["test_file", "Não encontrado agora"]);
    assert!(rows[3].is_active() && rows[3].has_css_class("nao-achado"));
    assert!(rows[..3].iter().all(|row| !row.is_active()));
    assert!(s.note().starts_with("test_file. Ligue só se souber"));
    s.ui.settings.dop.set_active(true);
    s.pump();
    // choosing a listed one: the row of the unlisted name goes, its entry in the file stays
    rows[0].set_active(true);
    s.pump();
    s.pump();
    assert_eq!(
        s.rows().len(),
        3,
        "the name the file no longer chooses leaves the list"
    );
    assert_eq!(Settings::read(s.home.path()).device.as_deref(), Some(DAC));
    assert!(
        config::remembered_dop(s.home.path(), "test_file"),
        "listing never drops it from the file"
    );
    assert!(!s.ui.settings.dop.is_active());
}

fn with_no_device_listed_the_page_says_so_in_plain_words() {
    let s = scene(Vec::new());
    s.open_page();
    assert!(s.rows().is_empty());
    assert!(s.ui.settings.empty.is_visible() && !s.ui.settings.list.is_visible());
    assert_eq!(
        s.ui.settings.empty.text(),
        "O Onda não achou nenhum aparelho de som para o modo exclusivo. Ligue um aparelho e abra esta página de novo."
    );
    assert!(!s.ui.settings.dop.is_sensitive());
}

fn while_the_exclusive_mode_is_on_the_choice_waits_for_its_next_start_and_the_page_says_so() {
    let s = scene(invented());
    s.player.choose_device(DAC).unwrap();
    s.open_page();
    // the mode is on (nothing plays: the button is asked for, the device not Onda's)
    s.player.set_exclusive(true);
    s.pump();
    let rows = s.rows();
    assert!(!s.ui.settings.message.is_visible());
    rows[1].set_active(true);
    s.pump();
    assert!(s.player.choice_waits());
    assert_eq!(
        Settings::read(s.home.path()).device.as_deref(),
        Some(DESK),
        "it is written"
    );
    assert_eq!(
        s.player.exclusive_device().as_deref(),
        Some(DAC),
        "the mode keeps its device"
    );
    assert!(s.ui.settings.message.is_visible());
    let said = s.ui.settings.message.text().to_string();
    assert!(
        said.contains("vale quando ele for ligado de novo") && said.contains("DAC USB de exemplo"),
        "{said}"
    );
    assert!(rows[1].is_active(), "the list shows what is chosen");
    // the person turns the mode off: it holds, and the page stops saying it waits
    s.player.set_exclusive(false);
    s.pump();
    assert!(!s.player.choice_waits() && !s.ui.settings.message.is_visible());
    assert_eq!(s.player.exclusive_device().as_deref(), Some(DESK));
}

fn a_file_that_cannot_be_written_is_said_on_the_page_and_nothing_changes() {
    let s = scene(invented());
    // a file where the folder of the settings should be
    std::fs::write(s.home.path().join("onda"), b"in the way").unwrap();
    s.open_page();
    let rows = s.rows();
    rows[0].set_active(true);
    s.pump();
    assert!(s.ui.settings.message.is_visible());
    let said = s.ui.settings.message.text().to_string();
    assert!(
        said.starts_with("Não foi possível gravar a escolha") && said.contains("Nada mudou"),
        "{said}"
    );
    assert!(!s.rows()[0].is_active(), "the list goes back to what is in force");
    assert_eq!(s.player.exclusive_device(), None);
    assert_eq!(std::fs::read(s.home.path().join("onda")).unwrap(), b"in the way");
    assert!(!s.ui.settings.dop.is_sensitive());
}

fn a_file_with_an_error_is_left_alone_and_the_page_says_to_fix_it() {
    let s = scene(invented());
    std::fs::create_dir_all(config::dir(s.home.path())).unwrap();
    let path = config::dir(s.home.path()).join("config.toml");
    std::fs::write(&path, "this is not [toml").unwrap();
    s.open_page();
    s.rows()[0].set_active(true);
    s.pump();
    assert!(
        s.ui.settings
            .message
            .text()
            .contains("tem um erro e não foi mexido")
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "this is not [toml");
    assert_eq!(s.player.exclusive_device(), None);
}

/// One display for all of them: GTK starts once in a process.
#[test]
fn the_part_som_of_the_settings_page() {
    setup();
    let display = Broadway::start(90);
    display.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    the_page_lists_the_devices_marks_the_chosen_one_and_writes_what_is_chosen();
    a_device_the_file_names_and_the_list_lacks_is_shown_as_not_found_and_is_never_dropped_from_the_file();
    with_no_device_listed_the_page_says_so_in_plain_words();
    while_the_exclusive_mode_is_on_the_choice_waits_for_its_next_start_and_the_page_says_so();
    a_file_that_cannot_be_written_is_said_on_the_page_and_nothing_changes();
    a_file_with_an_error_is_left_alone_and_the_page_says_to_fix_it();
}
