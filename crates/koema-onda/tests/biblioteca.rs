//! The page "Biblioteca", with songs made up for it. On a private display, no window on any real screen, no sound.

mod common;
mod names;
mod widgets;

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    indexer::{Indexer, NoFolder, Report},
    library::{Kept, Problem, Song},
    look::Look,
    player::{Player, State},
    shelf::Order,
    track::Track,
    ui::{OPENS_WITHIN, Page, Ui},
};
use names::*;
use widgets::*;

const SECOND: u64 = 1_000_000_000;

/// Song `at` of a library: its title is its number, so that the order by title is that of the numbers.
fn song(at: usize) -> Kept {
    let song = Song {
        sound: format!("/nowhere/{at:05}.flac").into(),
        title: format!("Faixa {at:05}"),
        artist: format!("Artista {}", at / 20),
        album: format!("Disco {}", at / 10),
        duration: Some(60 * SECOND),
        ..Song::default()
    };
    Kept {
        id: (at as i64, 0),
        added: at as i64,
        song,
    }
}

fn songs(which: impl IntoIterator<Item = usize>) -> Vec<Kept> {
    which.into_iter().map(song).collect()
}

struct Window {
    ui: Ui,
    player: Player,
    context: glib::MainContext,
    list: gtk::ListView,
    home: tempfile::TempDir,
    _broadway: Broadway,
}

impl Window {
    fn new() -> Self {
        setup();
        let broadway = Broadway::start(98);
        broadway.use_in_this_process();
        gtk::init().expect("GTK starts on the private display");
        let app = gtk::Application::builder()
            .application_id("org.koema.OndaTest")
            .build();
        app.register(None::<&gtk::gio::Cancellable>).ok();
        let player = Player::new(sink().0).unwrap();
        let ui = Ui::new(&app, &player, &Look::new(true));
        ui.window.set_default_size(1000, 800);
        ui.window.present();
        let home = temp();
        ui.biblioteca.set_settings_home(home.path());
        let window = Self {
            list: list_of(&ui.window, true),
            context: glib::MainContext::default(),
            ui,
            player,
            home,
            _broadway: broadway,
        };
        pump(&window.context, 500);
        window
    }

    /// Gives the page these songs, and waits until it has them on the screen.
    fn show(&self, songs: Vec<Kept>) {
        let count = songs.len();
        self.ui.biblioteca.show(songs);
        self.until("the songs are in the list", || {
            self.ui.biblioteca.titles().len() == count
        });
        drawn(&self.ui.window, &self.context);
    }

    fn until(&self, what: &str, done: impl FnMut() -> bool) {
        wait(&self.context, 20, what, done);
    }

    /// The titles on the screen, from the top, and how far under the edge the first begins.
    fn seen(&self) -> (Vec<String>, i32) {
        let lines = on_screen(&self.list);
        let card = card_of(&self.list);
        let top = lines
            .first()
            .map_or(0, |line| line.compute_bounds(&card).unwrap().y() as i32);
        (lines.iter().map(title).collect(), top)
    }

    fn line(&self, called: &str) -> gtk::Widget {
        let line = lines_in(&self.list)
            .into_iter()
            .find(|line| title(line) == called);
        line.unwrap_or_else(|| panic!("{called} is not made"))
    }

    fn row(&self, called: &str) -> gtk::Widget {
        self.line(called).parent().unwrap()
    }

    /// Does what the menu of a row does.
    fn act(&self, called: &str, action: &str) {
        // the menu is about the row the keyboard is on
        self.row(called).grab_focus();
        let keys = self.list.observe_controllers();
        let mut keys =
            (0..keys.n_items()).filter_map(|at| keys.item(at).and_downcast::<gtk::EventControllerKey>());
        let key = |keys: gtk::EventControllerKey| {
            keys.emit_by_name::<bool>(
                "key-pressed",
                &[&gtk::gdk::Key::Menu, &0u32, &gtk::gdk::ModifierType::empty()],
            )
        };
        assert!(keys.any(key), "the key opens the menu");
        self.list.activate_action(action, None).unwrap();
        pump(&self.context, 100);
    }

    fn fila(&self) -> Vec<String> {
        self.player
            .tracks()
            .into_iter()
            .map(|track| track.title)
            .collect()
    }
}

fn title(line: &gtk::Widget) -> String {
    let mut parts = Vec::new();
    walk(line, &mut parts);
    let title = parts.iter().find(|part| part.has_css_class("faixa-titulo"));
    title
        .and_then(|title| title.downcast_ref::<gtk::Label>())
        .unwrap()
        .text()
        .into()
}

fn button(window: &gtk::ApplicationWindow, called: &str) -> gtk::Button {
    let buttons = all_widgets(window)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok());
    let mut called = buttons.filter(|button| button.label().is_some_and(|label| label == called));
    called
        .find(|button| button.is_mapped())
        .expect("the button is there")
}

// GTK has one display for the whole process: one test does it all
#[test]
fn the_library_in_the_window() {
    let window = Window::new();
    let (ui, player, context) = (&window.ui, &window.player, &window.context);
    let page = &ui.biblioteca;
    assert_eq!(ui.current_page(), Page::Fila, "it opens on the Fila");
    ui.show(Page::Biblioteca);
    let empty = |title: &str| {
        let (said, _) = page.empty_says().expect("there is no list");
        assert_eq!(said, title);
    };

    // with no songs it says why
    empty("Procurando suas músicas…");
    let report = Report::default;
    page.tell(report());
    empty("Sua biblioteca está vazia");
    page.tell(Report {
        refused: vec![("/home/bia".into(), NoFolder::WholeHome)],
        ..report()
    });
    empty("O Onda não leu “/home/bia”");
    // no folder of the library was read: there is nothing to say of what they have
    let settings = window.home.path().join("onda");
    std::fs::create_dir_all(&settings).unwrap();
    let only = "[library]\nfolders = [\"/nowhere/Música\"]\n";
    std::fs::write(settings.join("config.toml"), only).unwrap();
    for why in [NoFolder::Missing, NoFolder::Unreadable, NoFolder::DoesNotAnswer] {
        page.tell(Report {
            refused: vec![("/nowhere/Música".into(), why)],
            ..report()
        });
        let hint = "Abra arquivos de música ou uma pasta, ou solte-os aqui.".to_owned();
        assert_eq!(
            page.empty_says(),
            Some(("Sua biblioteca está vazia".into(), hint)),
            "{why:?}"
        );
    }
    let problem = |problem| Report {
        problem: Some(problem),
        ..report()
    };
    page.tell(problem(Problem::Newer { found: 9, known: 4 }));
    empty("A biblioteca é de um Onda mais novo");
    page.tell(problem(Problem::Damaged("/nowhere/library-damaged.db".into())));
    empty("A biblioteca estava danificada");
    assert!(
        button(&ui.window, "Tentar de novo").is_visible(),
        "the next opening makes another"
    );
    let stopped = "A biblioteca parou de ser atualizada. O disco pode estar cheio.";
    let says = || {
        let mut labels = all_widgets(&ui.window)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok());
        labels.any(|label| label.is_mapped() && label.text() == stopped)
    };
    page.tell(problem(Problem::Folder(std::io::Error::other("full"))));
    assert!(!says(), "with no songs, the page is what says it");
    empty("A biblioteca não abriu");
    assert!(button(&ui.window, "Tentar de novo").is_visible());

    // the songs come as they are found: the row at the top of the screen, and the one the keyboard is on, stay
    window.show(songs((0..2000).step_by(2)));
    assert_eq!(page.empty_says(), None);
    assert_eq!(window.seen().0[0], "Faixa 00000");
    let place = card_of(&window.list).vadjustment();
    place.set_value(20_000.0);
    drawn(&ui.window, context);
    let (before, top) = window.seen();
    let focused = window.row(&before[2]);
    assert!(focused.grab_focus());
    window.show(songs(
        (0..2000).filter(|at| at % 2 == 0 || at % 40 == 1 || *at < 60),
    ));
    let (after, top_after) = window.seen();
    assert_eq!((&after[0], top_after), (&before[0], top), "nothing moved");
    let focus = gtk::prelude::GtkWindowExt::focus(&ui.window).expect("the keyboard is somewhere");
    assert_eq!(
        title(&focus.first_child().unwrap()),
        before[2],
        "the keyboard is on its song"
    );
    assert_eq!(focus, focused);

    // a disk that goes: its songs stay where they are, dimmed, with the reason; activating one does nothing
    let mut some = songs(0..100);
    some[2].song.away = true;
    window.show(some.clone());
    place.set_value(0.0);
    drawn(&ui.window, context);
    let away = window.line("Faixa 00002");
    assert!(away.has_css_class("faixa-ausente"));
    let why = "O arquivo não está ao alcance agora. Se está num disco, conecte-o.";
    assert_eq!(away.tooltip_text().as_deref(), Some(why));
    assert!(has_description(&window.row("Faixa 00002"), why));
    assert!(has_label(
        &window.row("Faixa 00002"),
        "Faixa 00002, Artista 0, Disco 0, 1:00, indisponível"
    ));
    assert!(has_label(
        &window.row("Faixa 00001"),
        "Faixa 00001, Artista 0, Disco 0, 1:00"
    ));
    assert!(has_label(&window.list, "Biblioteca, 100 faixas."));
    assert!(!is_selectable(&window.row("Faixa 00001")));
    let activate = |at: u32| window.list.emit_by_name::<()>("activate", &[&at]);
    activate(2);
    assert!(player.is_empty() && page.said().is_none());
    // and it comes back in its place
    some[2].song.away = false;
    page.show(some.clone());
    window.until("it is no longer dimmed", || {
        !window.line("Faixa 00002").has_css_class("faixa-ausente")
    });
    some[2].song.away = true;
    window.show(some.clone());

    // playing a song swaps the Fila for the list, without the ones out of reach, and it can be undone
    let dir = temp();
    let tone = path_in(&dir, "tone.wav");
    write_wav(&tone, RATE as u32, &vec![1000; RATE as usize * 30]);
    for kept in &mut some {
        kept.song.sound = tone.clone();
    }
    window.show(some.clone());
    let own: Vec<Track> = ["Minha 1", "Minha 2"]
        .map(|title| Track {
            title: title.into(),
            ..Track::from_path(&tone)
        })
        .into();
    player.append(own.clone());
    player.play_index(1);
    window.until("it plays", || {
        player.state() == State::Playing && player.position().unwrap_or(0) > 0
    });
    player.seek(10 * SECOND);
    window.until("it is there", || {
        player.position().is_some_and(|at| at >= 10 * SECOND)
    });
    // the one out of reach has the path of a file that is there, and is of the others: it is not played by it
    window.row("Faixa 00002").grab_focus();
    activate(2);
    let press = |key: gtk::gdk::Key, held: gtk::gdk::ModifierType| {
        let all = window.list.observe_controllers();
        let mut keys =
            (0..all.n_items()).filter_map(|at| all.item(at).and_downcast::<gtk::EventControllerKey>());
        assert!(keys.any(|keys| keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &held])));
    };
    press(gtk::gdk::Key::space, gtk::gdk::ModifierType::empty());
    press(gtk::gdk::Key::Return, gtk::gdk::ModifierType::CONTROL_MASK);
    press(gtk::gdk::Key::Menu, gtk::gdk::ModifierType::empty());
    let all_menus = || -> Vec<gtk::PopoverMenu> {
        let all = all_widgets(&ui.window).into_iter();
        all.filter_map(|widget| widget.downcast().ok()).collect()
    };
    let menu_is_open = || all_menus().iter().any(|menu| menu.is_visible());
    assert!(!menu_is_open(), "it has no menu");
    // nor when it went out of reach with its menu open
    for action in ["biblioteca.tocar", "biblioteca.adicionar"] {
        let mut within = some.clone();
        within[2].song.away = false;
        window.show(within);
        window.until("it is within reach", || {
            !window.line("Faixa 00002").has_css_class("faixa-ausente")
        });
        window.row("Faixa 00002").grab_focus();
        press(gtk::gdk::Key::Menu, gtk::gdk::ModifierType::empty());
        assert!(menu_is_open(), "it has a menu");
        page.show(some.clone());
        window.until("it is out of reach", || {
            window.line("Faixa 00002").has_css_class("faixa-ausente")
        });
        window.list.activate_action(action, None).unwrap();
        pump(context, 300);
        assert_eq!(window.fila(), ["Minha 1", "Minha 2"], "{action}");
        all_menus().iter().for_each(|menu| menu.popdown());
        window.until("the menu goes", || !menu_is_open());
    }
    pump(context, 300);
    assert_eq!(window.fila(), ["Minha 1", "Minha 2"]);
    assert_eq!(player.current(), Some(1));
    player.seek(10 * SECOND);
    window.until("it is there again", || {
        player.position().is_some_and(|at| at >= 10 * SECOND)
    });
    // the song goes on by as long as the machine takes, and no further
    let (left, begun) = (player.position().unwrap(), std::time::Instant::now());
    activate(5);
    assert_eq!(player.len(), 99);
    assert_eq!(player.current_track().unwrap().title, "Faixa 00005");
    assert!(!window.fila().contains(&"Faixa 00002".to_owned()));
    assert_eq!(page.said().as_deref(), Some("A Fila foi trocada."));
    assert_eq!(ui.current_page(), Page::Biblioteca, "the page stays");
    // the files being read are no change of the Fila
    pump(context, 1000);
    assert!(page.said().is_some());
    button(&ui.window, "Desfazer").emit_clicked();
    assert_eq!(window.fila(), ["Minha 1", "Minha 2"]);
    assert_eq!((player.current(), player.state()), (Some(1), State::Playing));
    // the first place that is known: from the beginning, it would come to `left` too
    let mut at = None;
    window.until("it plays again", || {
        at = player.position();
        at.is_some()
    });
    let furthest = left + begun.elapsed().as_nanos() as u64 + SECOND;
    assert!((left..furthest).contains(&at.unwrap()), "{at:?}, left at {left}");
    assert_eq!(page.said(), None);

    // two in a row: the way back is to the Fila the person made, not to the list of the first one
    activate(5);
    activate(7);
    assert_eq!(player.current_track().unwrap().title, "Faixa 00007");
    button(&ui.window, "Desfazer").emit_clicked();
    assert_eq!(window.fila(), ["Minha 1", "Minha 2"]);
    assert_eq!(player.current(), Some(1));
    // and a list of the library that something was added to is the person's own too
    activate(5);
    window.act("Faixa 00001", "biblioteca.adicionar");
    activate(7);
    button(&ui.window, "Desfazer").emit_clicked();
    assert_eq!(
        (player.len(), window.fila().last().unwrap().as_str()),
        (100, "Faixa 00001")
    );
    player.clear();
    player.append(own.clone());

    // a file that is still being opened when the Fila is swapped goes to its end, and there is no way back then
    let (late, listed) = (path_in(&dir, "tarde.m3u"), path_in(&dir, "Tardia.wav"));
    std::fs::copy(&tone, &listed).unwrap();
    std::fs::write(&late, "Tardia.wav\n").unwrap();
    let held = Held::new(&late);
    ui.open_paths(&[late], false);
    window.until("the list is being read", || held.is_waited_for());
    activate(5);
    assert_eq!(page.said().as_deref(), Some("A Fila foi trocada."));
    drop(held);
    window.until("the file comes", || player.len() == 100);
    assert_eq!(window.fila().last().unwrap(), "Tardia");
    assert_eq!(
        player.current_track().unwrap().title,
        "Faixa 00005",
        "what plays goes on"
    );
    assert_eq!(page.said(), None);
    // (opening a file shows the Fila)
    ui.show(Page::Biblioteca);
    player.clear();
    player.append(own.clone());
    player.play_index(1);

    // the menu of a row: at the end of the Fila, and the way back is not offered for that
    window.act("Faixa 00001", "biblioteca.adicionar");
    assert_eq!(window.fila(), ["Minha 1", "Minha 2", "Faixa 00001"]);
    assert_eq!(player.current(), Some(1));
    assert_eq!(page.said().as_deref(), Some("Faixa 00001 entrou no fim da Fila."));
    window.act("Faixa 00004", "biblioteca.tocar");
    assert_eq!(player.current_track().unwrap().title, "Faixa 00004");
    // once something else changes the Fila there is no way back
    player.clear();
    assert_eq!(page.said(), None);

    // the order: said on the button, kept, and the list starts again from the top
    place.set_value(2000.0);
    drawn(&ui.window, context);
    page.sort_by(Order::Added);
    window.until("the newest is first", || page.titles()[0] == "Faixa 00099");
    drawn(&ui.window, context);
    assert_eq!(window.seen().0[0], "Faixa 00099");
    assert_eq!(
        koema_onda::config::library_order(window.home.path()),
        Order::Added
    );
    assert!(texts_of(&ui.window).contains(&"Ordenar: adicionadas há pouco".to_owned()));
    page.sort_by(Order::Title);
    window.until("by title again", || page.titles()[0] == "Faixa 00000");

    // the Fila shows the song that plays, and the keyboard starts from it: from an empty Fila, with one that was
    // scrolled elsewhere, with the next song playing by then, and after the way back
    let fila_shows = |called: &str| {
        ui.show(Page::Fila);
        drawn(&ui.window, context);
        pump(context, 300);
        let fila = list_of(&ui.window, false);
        let seen: Vec<_> = on_screen(&fila).iter().map(title).collect();
        assert!(
            seen.contains(&called.to_owned()),
            "{called} is on the screen: {seen:?}"
        );
        fila.grab_focus();
        let focus = gtk::prelude::GtkWindowExt::focus(&ui.window).unwrap();
        assert_eq!(
            focus.first_child().map(|line| title(&line)).as_deref(),
            Some(called)
        );
        ui.show(Page::Biblioteca);
        drawn(&ui.window, context);
    };
    let mut many = songs(0..1000);
    many.iter_mut().for_each(|kept| kept.song.sound = tone.clone());
    window.show(many);
    activate(700);
    fila_shows("Faixa 00700");
    player.clear();
    let mine = |at: usize| Track {
        title: format!("Minha {at}"),
        ..Track::from_path(&tone)
    };
    player.append((0..200).map(mine).collect());
    player.play_index(150);
    for at in [900, 30, 500] {
        activate(at);
        fila_shows(&format!("Faixa {at:05}"));
    }
    activate(800);
    player.next();
    fila_shows("Faixa 00801");
    button(&ui.window, "Desfazer").emit_clicked();
    fila_shows("Minha 150");

    // every control has a name, narrow too
    assert_eq!(nameless(&ui.window), Vec::<String>::new());
    narrow_to(&ui.window, context, 420);
    assert_eq!(nameless(&ui.window), Vec::<String>::new());

    // the library itself: a folder is read, a file from outside plays and does not come to the library
    let folders = temp();
    let music = folders.path().join("Música");
    std::fs::create_dir(&music).unwrap();
    let (data, home, only) = (
        folders.path().join("data"),
        folders.path().join("home"),
        vec![music.clone(), folders.path().join("Vídeos")],
    );
    std::fs::create_dir(&home).unwrap();
    let settings = window.home.path().join("onda");
    let list = |list: &[PathBuf]| {
        let text = format!("[library]\nfolders = {list:?}\n");
        std::fs::write(settings.join("config.toml"), text).unwrap();
    };
    page.show(Vec::new());
    window.until("nothing is there", || page.titles().is_empty());
    // with no folder; with one that is missing; and with one more, which has nothing
    let start = move || Indexer::stay(&data, &home, &only);
    let hint = |begin: &str| page.empty_says().is_some_and(|(_, hint)| hint.starts_with(begin));
    list(&[]);
    page.follow(None, start.clone());
    window.until("it asks for a folder", || {
        hint("Nenhuma pasta é lida agora. Adicione uma em Configurações.")
    });
    list(&[folders.path().join("Vídeos")]);
    page.follow(None, start.clone());
    window.until("it asks for files", || {
        hint("Abra arquivos de música ou uma pasta")
    });
    list(&[music.clone(), folders.path().join("Vídeos")]);
    page.follow(Some(music.clone()), start.clone());
    window.until("it says that nothing was found", || {
        hint("O Onda não achou músicas nas pastas da biblioteca. Adicione outra pasta em Configurações")
    });
    std::fs::copy(&tone, music.join("Dentro.wav")).unwrap();
    window.until("the file is found", || page.titles() == ["Dentro"]);
    let outside: PathBuf = folders.path().join("Fora.wav");
    std::fs::copy(&tone, &outside).unwrap();
    ui.open_paths(&[outside], true);
    window.until("it plays", || {
        player.current_track().is_some_and(|track| track.title == "Fora")
    });
    std::fs::copy(&tone, music.join("Depois.wav")).unwrap();
    window.until("the new one comes", || page.titles() == ["Dentro", "Depois"]);
    std::fs::remove_file(music.join("Dentro.wav")).unwrap();
    window.until("the one deleted goes", || page.titles() == ["Depois"]);

    // the disk fills up with songs in the list: SQLite cannot write, the reading stops, and the page says so
    let file = folders.path().join("data/onda/library.db");
    let full = "CREATE TRIGGER full BEFORE INSERT ON files BEGIN SELECT RAISE(ABORT, 'full'); END";
    rusqlite::Connection::open(&file)
        .unwrap()
        .execute_batch(full)
        .unwrap();
    ui.show(Page::Biblioteca);
    std::fs::copy(&tone, music.join("Outra.wav")).unwrap();
    window.until("it says that it stopped", says);
    assert_eq!(page.titles(), ["Depois"], "the list stays");
    // beside what was done to the Fila, which goes by itself
    activate(0);
    window.until("both are said", || page.said().is_some() && says());
    assert_eq!(nameless(&ui.window), Vec::<String>::new());
    let height = ui.window.measure(gtk::Orientation::Vertical, ui.window.width()).0;
    assert!(height <= 768 - 48, "{height}");
    // the X of each closes that one
    let closes = |of_stopped: bool| {
        let mut buttons = all_widgets(&ui.window)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .filter(|button| {
                button.is_mapped() && button.tooltip_text().as_deref() == Some("Fechar a mensagem")
            });
        let one = buttons.find(|button| {
            let words = button.parent().and_then(|notice| notice.first_child());
            let words = words.and_downcast::<gtk::Label>().unwrap();
            words.text().starts_with("A biblioteca ") == of_stopped
        });
        one.unwrap().emit_clicked();
    };
    closes(false);
    assert!(says() && page.said().is_none());
    page.say_replaced();
    closes(true);
    assert!(!says() && page.said().is_some());
    // asked again with the disk still full, it says it again
    page.tell(Report {
        problem: Some(Problem::Folder(std::io::Error::other("full"))),
        ..report()
    });
    window.until("it is said", says);
    button(&ui.window, "Tentar de novo").emit_clicked();
    assert!(!says(), "it is being tried");
    window.until("it stopped again", says);
    // the file is found to be of another kind: it is said with the words of the page, and one of a newer Onda is not
    // to be tried again
    let any = |begin: &str| {
        let mut labels = all_widgets(&ui.window)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok());
        labels.any(|label| label.is_mapped() && label.text().starts_with(begin))
    };
    let tries = || {
        let buttons = all_widgets(&ui.window).into_iter();
        let mut buttons = buttons.filter_map(|widget| widget.downcast::<gtk::Button>().ok());
        buttons.any(|button| button.is_mapped() && button.label().as_deref() == Some("Tentar de novo"))
    };
    page.tell(problem(Problem::Damaged("/nowhere/library-damaged.db".into())));
    window.until("the damaged one", || {
        any("A biblioteca estava danificada. O Onda a guardou à parte") && tries()
    });
    page.tell(problem(Problem::Newer { found: 9, known: 4 }));
    window.until("the newer one", || {
        any("A biblioteca é de um Onda mais novo. Para usá-la, atualize o Onda.") && !tries()
    });
    assert!(!says());
    page.tell(problem(Problem::Folder(std::io::Error::other("full"))));
    window.until("the disk again", || says() && tries());
    // and with room, it goes on
    let room = rusqlite::Connection::open(&file).unwrap();
    room.execute_batch("DROP TRIGGER full").unwrap();
    button(&ui.window, "Tentar de novo").emit_clicked();
    window.until("the song that did not fit is there", || {
        page.titles() == ["Depois", "Outra"]
    });
    pump(context, 1500);
    assert!(!says());

    // (the half a minute that it may take is of the test: longer than the two seconds each try takes)
    OPENS_WITHIN.set(Duration::from_secs(6));
    // another Onda has the library while it is tried again: after a while, it says that it stopped, until it opens
    let other = std::fs::File::open(folders.path().join("data/onda/library.lock")).unwrap();
    other.lock().unwrap();
    page.tell(problem(Problem::Folder(std::io::Error::other("full"))));
    window.until("it can be tried again", says);
    button(&ui.window, "Tentar de novo").emit_clicked();
    pump(context, 1000);
    assert!(!says(), "it is being tried");
    let unopened = "A biblioteca não abriu. Outro programa pode estar usando o arquivo, ou o disco está cheio. Abrir arquivos continua funcionando.";
    wait(context, 60, "it says that it did not open", || any(unopened));
    assert!(tries() && !says());
    closes(true);
    pump(context, 2000);
    assert!(!any(unopened) && !says(), "closed, it does not come back");
    // (its button went with it: only the test presses it now)
    let hidden = all_widgets(&ui.window)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .find(|button| button.label().as_deref() == Some("Tentar de novo"));
    hidden.unwrap().emit_clicked();
    wait(context, 60, "it says so again", || any(unopened));
    drop(other);
    window.until("it opened, and no longer says it", || !any(unopened));
    pump(context, 1500);
    assert!(!any(unopened) && !says());
    assert_eq!(page.titles(), ["Depois", "Outra"]);

    // the same with nothing in the list, as when it opens beside another Onda: the window answers all the time, says
    // after a while that there is no library, and has the songs by itself when the other one ends
    page.close();
    window.show(Vec::new());
    let longest = |seconds: u64| {
        let (begun, mut longest) = (Instant::now(), Duration::ZERO);
        while begun.elapsed() < Duration::from_secs(seconds) {
            let turn = Instant::now();
            context.iteration(false);
            longest = longest.max(turn.elapsed());
            std::thread::sleep(Duration::from_millis(5));
        }
        longest
    };
    let other = std::fs::File::open(folders.path().join("data/onda/library.lock")).unwrap();
    other.lock().unwrap();
    page.follow(Some(music.clone()), start.clone());
    let mut most = longest(4);
    empty("Procurando suas músicas…");
    most = most.max(longest(4));
    empty("A biblioteca não abriu");
    drop(other);
    window.until("the songs come", || page.titles() == ["Depois", "Outra"]);
    // and one that is only writing, for longer than the two seconds that the library waits
    page.close();
    window.show(Vec::new());
    let writes = rusqlite::Connection::open(&file).unwrap();
    writes.execute_batch("BEGIN EXCLUSIVE").unwrap();
    page.follow(Some(music.clone()), start.clone());
    most = most.max(longest(4));
    empty("Procurando suas músicas…");
    writes.execute_batch("ROLLBACK").unwrap();
    window.until("the songs come again", || page.titles() == ["Depois", "Outra"]);
    // a library that breaks: the notice says that a new one is built when it is tried again, and so it is, at once
    let damaged = "O Onda a guardou à parte e monta outra quando você tentar de novo ou abrir o Onda outra vez. Suas músicas não foram alteradas.";
    let tries_again = || {
        let buttons = all_widgets(&ui.window).into_iter();
        let mut buttons = buttons.filter_map(|widget| widget.downcast::<gtk::Button>().ok());
        let one =
            buttons.find(|button| button.is_mapped() && button.label().as_deref() == Some("Tentar de novo"));
        one.expect("it can be tried again").emit_clicked();
    };
    let kept_apart = || {
        let names = std::fs::read_dir(file.parent().unwrap()).unwrap();
        let names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names.filter(|name| name.starts_with("library-damaged")).count()
    };
    std::fs::write(&file, vec![7; 100_000]).unwrap();
    std::fs::copy(&tone, music.join("Mais.wav")).unwrap();
    window.until("it says what happened", || {
        any(&format!("A biblioteca estava danificada. {damaged}"))
    });
    assert_eq!((page.titles().len(), kept_apart(), file.exists()), (2, 1, false));
    tries_again();
    window.until("the new library has the songs", || {
        page.titles() == ["Depois", "Mais", "Outra"]
    });
    window.until("nothing is said any more", || {
        !any("A biblioteca estava danificada")
    });
    assert!(file.exists());
    // and with no song in the list, the page says it
    page.close();
    window.show(Vec::new());
    std::fs::write(&file, vec![7; 100_000]).unwrap();
    page.follow(Some(music.clone()), start);
    window.until("the page says what happened", || {
        page.empty_says() == Some(("A biblioteca estava danificada".into(), damaged.into()))
    });
    tries_again();
    window.until("the songs are there", || {
        page.titles() == ["Depois", "Mais", "Outra"]
    });
    assert_eq!(kept_apart(), 2);
    println!("{most:?} in the longest turn of the window");
    // a window that waited for the library would stand still for the two seconds that the library does
    assert!(most < Duration::from_secs(2), "{most:?}");
    page.close();
}
