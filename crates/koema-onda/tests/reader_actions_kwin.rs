//! What a screen reader can do, and not only read: choose a page, the mode of the sound and a device. On a real
//! accessibility bus, a private one, and on a KWin of the test's own, with no screen.
//!
//! By hand, on a computer that has `kwin_wayland` and `at-spi2-registryd`:
//!
//! ```sh
//! cargo test --offline --locked -p koema-onda --test reader_actions_kwin -- --ignored --nocapture
//! ```

mod common;
mod kwin;
mod widgets;

use common::{die_with_parent::SpawnTied, *};
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use koema_onda::{
    config::Settings,
    indexer::Report,
    library::{Kept, Problem, Song},
    look::Look,
    player::{Button, Player},
    track::Track,
    ui::{Page, Ui},
};
use onda_exclusivo::{Kind, Listed};
use widgets::*;

const IT: &str = "org.a11y.atspi.Accessible";
const ACTION: &str = "org.a11y.atspi.Action";

/// The bus as a screen reader has it.
struct Reader(gio::DBusConnection);

impl Reader {
    /// Asks. The window answers in the same thread, so its turns go on meanwhile.
    fn ask(
        &self,
        (name, path): (&str, &str),
        method: (&str, &str),
        with: Option<glib::Variant>,
    ) -> Option<glib::Variant> {
        let (tell, told) = std::sync::mpsc::channel();
        self.0.call(
            Some(name),
            path,
            method.0,
            method.1,
            with.as_ref(),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
            move |answer| drop(tell.send(answer.ok())),
        );
        loop {
            glib::MainContext::default().iteration(true);
            if let Ok(answer) = told.try_recv() {
                return answer.map(|answer| answer.child_value(0));
            }
        }
    }

    /// Where the one called `name` is, below `at`.
    fn find(&self, at: (&str, &str), name: &str) -> Option<(String, String)> {
        let its = Some((IT, "Name").to_variant());
        let called = self.ask(at, ("org.freedesktop.DBus.Properties", "Get"), its);
        let called = called.and_then(|called| called.as_variant()?.get::<String>());
        let role = self.ask(at, (IT, "GetRoleName"), None)?;
        // the words on it have its name too, and are not what is pressed
        if called.as_deref() == Some(name) && role.str() != Some("label") {
            println!("{name}: {role}, {:?}", self.ask(at, (ACTION, "GetActions"), None));
            return Some((at.0.to_owned(), at.1.to_owned()));
        }
        let children = self.ask(at, (IT, "GetChildren"), None)?;
        children.iter().find_map(|child| {
            let (bus, path) = (child.child_value(0), child.child_value(1));
            self.find((bus.str()?, path.str()?), name)
        })
    }

    /// The name, the role and the place of each row of the list called `name`.
    fn rows(&self, name: &str) -> Vec<(String, String, String)> {
        let root = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root");
        let (bus, path) = self
            .find(root, name)
            .unwrap_or_else(|| panic!("{name} is not there"));
        let rows = self.ask((&bus, &path), (IT, "GetChildren"), None).unwrap();
        let row = |row: glib::Variant| {
            let (bus, path) = (row.child_value(0), row.child_value(1));
            let at = (bus.str().unwrap(), path.str().unwrap());
            let its = Some((IT, "Name").to_variant());
            let called = self.ask(at, ("org.freedesktop.DBus.Properties", "Get"), its);
            let role = self.ask(at, (IT, "GetRoleName"), None).unwrap();
            let more = self.ask(at, (IT, "GetAttributes"), None).unwrap();
            let more = more.get::<std::collections::BTreeMap<String, String>>().unwrap();
            let place = |what: &str| more.get(what).cloned().unwrap_or_default();
            (
                called.unwrap().as_variant().unwrap().get().unwrap(),
                role.str().unwrap().to_owned(),
                format!("{} de {}", place("posinset"), place("setsize")),
            )
        };
        rows.iter().map(row).collect()
    }

    /// Does the first thing that the one called `name` can do.
    fn press(&self, name: &str) {
        let root = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root");
        let (bus, path) = self
            .find(root, name)
            .unwrap_or_else(|| panic!("{name} is not there"));
        let done = self.ask((&bus, &path), (ACTION, "DoAction"), Some((0i32,).to_variant()));
        assert_eq!(done.and_then(|done| done.get()), Some(true), "{name}");
        pump(&glib::MainContext::default(), 300);
    }
}

#[test]
#[ignore = "by hand: it needs kwin_wayland and at-spi2-registryd"]
fn a_screen_reader_chooses_a_page_the_mode_and_a_device() {
    setup();
    let bus = Bus::start("kwin");
    // the one of the screen reader is another, as in a desktop: it ends alone at the end of this
    let accessible = Bus::start("accessible");
    let (_kwin, socket) = kwin::start(&bus);
    let _registry = kwin::Kwin(
        std::process::Command::new("/usr/lib/at-spi2-registryd")
            .env_clear()
            .envs(barrier_env())
            .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
            .env("AT_SPI_BUS_ADDRESS", &accessible.address)
            .spawn_tied()
            .expect("the registry of accessible programs starts"),
    );
    // SAFETY: before GTK starts
    unsafe {
        std::env::set_var("AT_SPI_BUS_ADDRESS", &accessible.address);
        std::env::set_var("GTK_A11Y", "atspi");
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    gtk::init().expect("GTK starts on the KWin of the test");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gio::Cancellable>).ok();
    let player = Player::new(sink().0).unwrap();
    player.set_device_lister(|| {
        ["Um", "Dois"]
            .map(|at| Listed {
                name: format!("hw:CARD={at},DEV=0"),
                label: format!("Aparelho {at}"),
                kind: Some(Kind::Usb),
            })
            .into()
    });
    let one = Settings {
        device: Some("hw:CARD=Um,DEV=0".into()),
        dop: false,
    };
    player.configure_exclusive(one, None);
    player.set_output_factory(|_| panic!("nothing plays: no device is opened"));
    let home = temp();
    player.set_settings_home(home.path().to_owned());
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    pump(&glib::MainContext::default(), 1000);
    let reader = Reader(
        gio::DBusConnection::for_address_sync(
            &accessible.address,
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
            gio::Cancellable::NONE,
        )
        .unwrap(),
    );

    let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let hears = heard.clone();
    #[allow(deprecated, reason = "the bus of the test ends with it")]
    reader.0.signal_subscribe(
        None,
        Some("org.a11y.atspi.Event.Object"),
        Some("Announcement"),
        None,
        None,
        gio::DBusSignalFlags::NONE,
        move |_, _, _, _, _, said| {
            let said = said.child_value(3).as_variant().unwrap();
            hears.borrow_mut().push(said.str().unwrap().to_owned());
        },
    );
    let told = || {
        pump(&glib::MainContext::default(), 1000);
        let told = heard.take();
        println!("{told:?}");
        told
    };
    // of the pages, only one was ever on the screen
    let begins = ui.current_page();
    ui.fila.say("Isto parou.");
    ui.biblioteca.say_added("Barco");
    let first = told();
    println!("it begins on {begins:?}");
    assert_eq!(first, ["Isto parou.", "Barco entrou no fim da Fila."]);

    reader.press("Reproduzindo agora");
    assert_eq!(ui.current_page(), Page::Agora);
    // that page is the whole window: the pages are at the side again after it
    reader.press("Voltar");
    reader.press("Configurações");
    assert_eq!(ui.current_page(), Page::Settings);
    reader.press("Aparelho Dois");
    assert_eq!(
        player.chosen_settings().device.as_deref(),
        Some("hw:CARD=Dois,DEV=0")
    );
    reader.press("Modo exclusivo");
    assert_ne!(player.exclusive_button(), Button::Off);
    reader.press("Modo compartilhado");
    assert_eq!(player.exclusive_button(), Button::Off);
    reader.press("Fila");
    assert_eq!(ui.current_page(), Page::Fila);

    // the rows of the library are to it what the rows of the Fila are: a list, and the place of each in it
    let titles = ["Barco", "Ciranda", "Farol"];
    player.append(
        titles
            .map(|title| Track::from_path(std::path::Path::new(&format!("/nowhere/{title}.flac"))))
            .into(),
    );
    pump(&glib::MainContext::default(), 500);
    let fila = reader.rows("Fila, 3 faixas.");
    reader.press("Biblioteca");
    assert_eq!(ui.current_page(), Page::Biblioteca);
    let kept = |(at, title): (usize, &str)| Kept {
        id: (at as i64, 0),
        added: 0,
        song: Song {
            sound: format!("/nowhere/{title}.flac").into(),
            title: title.into(),
            ..Song::default()
        },
    };
    ui.biblioteca
        .show(titles.into_iter().enumerate().map(kept).collect());
    pump(&glib::MainContext::default(), 500);
    let library = reader.rows("Biblioteca, 3 faixas.");
    println!("{fila:?}\n{library:?}");
    let shape = |rows: &[(String, String, String)]| {
        rows.iter()
            .map(|(_, role, place)| (role.clone(), place.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(&library), shape(&fila));
    let places: Vec<_> = library.iter().map(|(_, _, place)| place.as_str()).collect();
    assert_eq!(places, ["1 de 3", "2 de 3", "3 de 3"]);
    let names: Vec<_> = library.iter().map(|(name, _, _)| name.as_str()).collect();
    for (name, title) in names.iter().zip(titles) {
        assert!(name.contains(title), "{names:?}");
    }

    // what the window says is told, and once
    heard.take();
    let stopped = || Report {
        read: 1,
        problem: Some(Problem::Folder(std::io::Error::other("full"))),
        ..Report::default()
    };
    ui.biblioteca.tell(stopped());
    ui.biblioteca.say_replaced();
    ui.biblioteca.tell(stopped());
    pump(&glib::MainContext::default(), 1000);
    let mut wrong = Vec::new();
    let mut is = |what: &str, told: Vec<String>, wanted: &[&str]| {
        if told != wanted {
            wrong.push(format!("{what}: {told:?}"));
        }
    };
    let words = "A biblioteca parou de ser atualizada. O disco pode estar cheio.";
    is("the library", told(), &[words, "A Fila foi trocada."]);
    ui.biblioteca.tell(Report {
        read: 1,
        ..Report::default()
    });
    ui.biblioteca.say_added("Barco");
    is(
        "the library again",
        told(),
        &["Procura terminada: 3 faixas.", "Barco entrou no fim da Fila."],
    );
    // the Fila, seen or not: what stopped the music is told on every page
    for page in [Page::Biblioteca, Page::Agora, Page::Fila] {
        ui.show(page);
        told();
        ui.fila.say_left_out("Isto ficou de fora.");
        ui.fila.say_with_detail("Isto parou.", "o detalhe");
        ui.fila.show_waiting(true);
        ui.fila.show_waiting(true);
        ui.fila.say_left_out_too("Isto também.");
        ui.fila.show_waiting(false);
        ui.fila.forget("Isto parou.");
        let wanted = [
            "Isto ficou de fora.",
            "Isto parou.",
            "Ainda abrindo o que você pediu…",
            "Isto também.",
        ];
        is(&format!("the Fila, on {page:?}"), told(), &wanted);
    }
    ui.open_paths(&[home.path().join("falta.wav")], false);
    wait_opened(&ui);
    let left_out = ui.fila.notice_text();
    is("what was left out", told(), &[&left_out]);
    // a choice that needs a device, and one that is not written
    let none = Settings {
        device: None,
        dop: false,
    };
    player.configure_exclusive(none, None);
    ui.show(Page::Settings);
    is("nothing yet", told(), &[]);
    reader.press("Modo exclusivo");
    ui.settings.show_state();
    is(
        "no device",
        told(),
        &["O modo exclusivo precisa de um aparelho. Escolha um na lista abaixo."],
    );

    // what the settings say of a choice, each once
    player.configure_exclusive(
        Settings {
            device: Some("hw:CARD=Dois,DEV=0".into()),
            dop: false,
        },
        None,
    );
    ui.settings.show_state();
    told();
    reader.press("Modo exclusivo");
    is("the exclusive mode", told(), &[]);
    reader.press("Aparelho Um");
    let waits = "O modo exclusivo está ligado: a escolha ficou gravada e vale quando ele for ligado de novo. \
                 Até lá o Onda toca em Aparelho Dois.";
    is("a choice that waits", told(), &[waits]);
    reader.press("Modo compartilhado");
    is("nothing waits", told(), &[]);
    let file = home.path().join("onda/config.toml");
    std::fs::write(&file, "this is not [toml").unwrap();
    reader.press("Aparelho Dois");
    let unreadable = "O arquivo de configurações do Onda tem um erro e não foi mexido. Corrija ou apague o arquivo \
                      onda/config.toml e escolha de novo.";
    is("a file with an error", told(), &[unreadable]);
    // a folder in its place: it cannot be read, nor written
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    reader.press("Aparelho Dois");
    let said = told();
    if !matches!(&said[..], [one] if one.starts_with("Não foi possível gravar a escolha (")) {
        is(
            "a choice that is not written",
            said,
            &["Não foi possível gravar a escolha (…). Nada mudou."],
        );
    }

    // in the small window, the big one is away, and it is the one that speaks
    ui.show(Page::Fila);
    player.play_index(0);
    ui.enter_mini();
    assert!(ui.is_mini() && !ui.window.is_visible());
    pump(&glib::MainContext::default(), 1000);
    told();
    ui.fila.say("Isto parou no pequeno.");
    is("in the small window", told(), &["Isto parou no pequeno."]);
    ui.leave_mini();
    pump(&glib::MainContext::default(), 1000);
    told();
    ui.fila.say("Isto parou no grande.");
    is("in the big window again", told(), &["Isto parou no grande."]);
    assert!(wrong.is_empty(), "{wrong:#?}");

    // and the keyboard does the same: Enter on the line at the foot
    let settings = all_widgets(&ui.window)
        .into_iter()
        .filter(|widget| widget.is::<gtk::ListBoxRow>() && widget.is_mapped())
        .last()
        .unwrap();
    assert!(settings.grab_focus());
    let mut keys = kwin::Mouse::new(&socket);
    pump(&glib::MainContext::default(), 600);
    keys.key(28);
    pump(&glib::MainContext::default(), 600);
    assert_eq!(ui.current_page(), Page::Settings);

    // the bus of the screen reader ends with Onda open: what is said then holds nothing, and ends nothing
    drop(accessible);
    pump(&glib::MainContext::default(), 1000);
    for at in 0..20 {
        let begun = std::time::Instant::now();
        let words = format!("Isto parou {at}.");
        ui.fila.say(&words);
        ui.show(if at % 2 == 0 { Page::Fila } else { Page::Biblioteca });
        pump(&glib::MainContext::default(), 50);
        // after what was left out, which stays
        assert!(
            ui.fila.notice_text().ends_with(&words),
            "{}",
            ui.fila.notice_text()
        );
        assert!(
            begun.elapsed() < std::time::Duration::from_secs(1),
            "{:?}",
            begun.elapsed()
        );
    }
    println!("said twenty times with no bus");
}
