//! The albums of the page "Biblioteca", with songs and covers made up for them. On a private display, no window on any
//! real screen, no sound.

mod common;
mod names;
mod widgets;

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    config::Settings,
    cover,
    library::{Kept, Song},
    look::Look,
    player::{Player, State},
    ui::{Page, Ui},
};
use names::*;
use onda_exclusivo::{Capabilities, DeviceError, DeviceFormat, Output, Sample, Sink, Written};
use widgets::*;

const SECOND: u64 = 1_000_000_000;

/// A device that keeps what it is given, apart for each time it is opened.
#[derive(Clone, Default)]
struct Device(Arc<Mutex<Vec<Vec<u8>>>>);

impl Output for Device {
    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        Ok(Capabilities {
            samples: vec![Sample::S16],
            rates: vec![RATE as u32],
            channels: vec![2],
            dsd: vec![],
        })
    }

    fn open(&mut self, _: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        self.0.lock().unwrap().push(Vec::new());
        Ok(Box::new(self.clone()))
    }
}

impl Sink for Device {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        // as long as they would sound, or nearly
        std::thread::sleep(Duration::from_micros(frames.len() as u64 * 4));
        let mut openings = self.0.lock().unwrap();
        openings.last_mut().unwrap().extend_from_slice(frames);
        Ok(Written {
            frames: frames.len() / 4,
            underrun: false,
        })
    }
    fn pause(&mut self, _: bool) -> Result<(), DeviceError> {
        Ok(())
    }
    fn drain(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
    fn discard(&mut self) {}
}

/// Song `number` of album `album`, in the folder of the album.
fn song(music: &Path, album: usize, number: usize) -> Kept {
    let folder = music.join(format!("album {album:04}"));
    let song = Song {
        sound: folder.join(format!("{number}.wav")),
        title: format!("Faixa {album:04}.{number}"),
        artist: format!("Artista {album:04}"),
        album: format!("Disco {album:04}"),
        number: Some(number as u32),
        duration: Some(60 * SECOND),
        ..Song::default()
    };
    let id = ((album * 100 + number) as i64, 0);
    let added = album as i64;
    Kept { id, added, song }
}

/// The songs of `count` albums of three. The folder of each is there, with a cover except every fifth.
fn library(music: &Path, count: usize) -> Vec<Kept> {
    let drawn: Vec<_> = (0..3).map(|seed| music.join(format!("{seed}.png"))).collect();
    drawn
        .iter()
        .enumerate()
        .for_each(|(seed, path)| draw_cover(path, seed));
    let mut songs = Vec::new();
    for album in 0..count {
        // the last first: the order is the page's
        songs.extend((1..=3).rev().map(|number| song(music, album, number)));
        let folder = music.join(format!("album {album:04}"));
        std::fs::create_dir(&folder).unwrap();
        for number in 1..=3 {
            std::fs::write(folder.join(format!("{number}.wav")), "no sound").unwrap();
        }
        if album % 5 != 4 {
            std::fs::copy(&drawn[album % 3], folder.join("cover.png")).unwrap();
        }
    }
    songs
}

fn text(widget: &gtk::Widget, class: &str) -> String {
    let mut parts = Vec::new();
    walk(widget, &mut parts);
    let part = parts.iter().find(|part| part.has_css_class(class));
    let label = part.and_then(|part| part.downcast_ref::<gtk::Label>());
    label.map(|label| label.text().into()).unwrap_or_default()
}

struct Window {
    ui: Ui,
    player: Player,
    context: glib::MainContext,
    grid: gtk::GridView,
    list: gtk::ListView,
}

impl Window {
    fn show(&self, songs: Vec<Kept>) {
        self.ui.biblioteca.show(songs.clone());
        wait(&self.context, 20, "the songs are in the list", || {
            self.ui.biblioteca.titles().len() == songs.len()
        });
        drawn(&self.ui.window, &self.context);
    }

    fn button(&self, called: &str) -> gtk::Button {
        all_widgets(&self.ui.window)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| {
                let says = button.label().or_else(|| button.tooltip_text());
                button.is_mapped() && says.is_some_and(|says| says == called)
            })
            .unwrap_or_else(|| panic!("there is no button {called}"))
    }

    /// The cards that are made: each is in the place of its album.
    fn cards(&self) -> Vec<gtk::Widget> {
        let mut found = Vec::new();
        walk(self.grid.upcast_ref(), &mut found);
        found.retain(|widget| widget.has_css_class("cartao-album") && widget.is_mapped());
        found
    }

    fn card(&self, called: &str) -> gtk::Widget {
        let mut cards = self.cards().into_iter();
        cards
            .find(|card| text(card, "faixa-titulo") == called)
            .unwrap_or_else(|| panic!("{called} is not made"))
    }

    fn has_cover(&self, called: &str) -> bool {
        let cover = self.card(called).first_child().unwrap();
        cover.downcast::<gtk::Image>().unwrap().paintable().is_some()
    }

    fn open(&self, at: u32) {
        self.grid.emit_by_name::<()>("activate", &[&at]);
        pump(&self.context, 200);
    }

    fn fila(&self) -> Vec<String> {
        self.player
            .tracks()
            .into_iter()
            .map(|track| track.title)
            .collect()
    }

    fn focus(&self) -> gtk::Widget {
        gtk::prelude::GtkWindowExt::focus(&self.ui.window).expect("the keyboard is somewhere")
    }

    fn says(&self, words: &str) -> bool {
        all_widgets(&self.ui.window)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
            .any(|label| label.is_mapped() && label.text() == words)
    }

    fn press(&self, on: &impl IsA<gtk::Widget>, key: gtk::gdk::Key) -> bool {
        self.press_with(on, key, gtk::gdk::ModifierType::empty())
    }

    fn press_with(
        &self,
        on: &impl IsA<gtk::Widget>,
        key: gtk::gdk::Key,
        held: gtk::gdk::ModifierType,
    ) -> bool {
        let all = on.observe_controllers();
        (0..all.n_items())
            .filter_map(|at| all.item(at).and_downcast::<gtk::EventControllerKey>())
            .any(|keys| keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &held]))
    }
}

impl Window {
    /// Does what an arrow does where the keyboard is in the cards: GTK has it as a shortcut of the grid.
    fn arrow(&self, called: &str) {
        let all = self.grid.observe_controllers();
        let does = (0..all.n_items())
            .filter_map(|at| all.item(at).and_downcast::<gtk::ShortcutController>())
            .flat_map(|keys| {
                (0..keys.n_items()).filter_map(move |at| keys.item(at).and_downcast::<gtk::Shortcut>())
            })
            .find(|shortcut| {
                shortcut
                    .trigger()
                    .is_some_and(|trigger| trigger.to_str() == called)
            })
            .unwrap_or_else(|| panic!("{called} does nothing"));
        let args = does.arguments();
        let action = does.action().unwrap();
        assert!(action.activate(gtk::ShortcutActionFlags::empty(), &self.grid, args.as_ref()));
    }
}

fn copies() -> (usize, u64) {
    let Ok(cards) = std::fs::read_dir(cover::cache_dir().join("cards")) else {
        return (0, 0);
    };
    let sizes: Vec<_> = cards
        // one being written has another name a moment later
        .filter_map(|card| card.unwrap().metadata().ok())
        .map(|card| card.len())
        .collect();
    (sizes.len(), sizes.iter().sum())
}

/// The memory of this process, in MB.
fn memory() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|line| line.starts_with("VmRSS:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() / 1024
}

// GTK has one display for the whole process: one test does it all
#[test]
fn the_albums_in_the_window() {
    setup();
    let broadway = Broadway::start(175);
    broadway.use_in_this_process();
    // the private display ends by itself when cards that were hidden are shown again, unless it is given whole pictures
    // SAFETY: nothing else of the test runs yet
    unsafe { std::env::set_var("GSK_RENDERER", "cairo") };
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let (to, heard) = sink();
    let player = Player::new(to).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1000, 800);
    ui.window.present();
    let (home, music) = (temp(), temp());
    ui.biblioteca.set_settings_home(home.path());
    ui.show(Page::Biblioteca);
    let grid = all_widgets(&ui.window)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::GridView>().ok());
    let window = Window {
        list: list_of(&ui.window, true),
        grid: grid.expect("the cards"),
        context: glib::MainContext::default(),
        ui,
        player,
    };
    let (ui, player, context) = (&window.ui, &window.player, &window.context);
    pump(context, 500);

    // it opens on the songs; the choice is there when there are songs
    let songs = library(music.path(), 100);
    window.show(songs.clone());
    assert!(window.list.is_mapped() && !window.grid.is_mapped());
    assert!(window.says("100 álbuns · 300 faixas · 300 min"));
    assert_eq!(copies(), (0, 0), "no cover is looked for before the cards");

    // the albums, by name; a cover is made for the cards that are near the screen and for no other
    window.button("Álbuns").emit_clicked();
    drawn(&ui.window, context);
    assert!(window.grid.is_mapped() && !window.list.is_mapped());
    assert_eq!(window.grid.model().unwrap().n_items(), 100);
    wait(context, 20, "the covers come", || {
        ["Disco 0000", "Disco 0001", "Disco 0003"]
            .iter()
            .all(|name| window.has_cover(name))
    });
    assert!(
        !window.has_cover("Disco 0004"),
        "a drawing for one without a cover"
    );
    let first = window.card("Disco 0000");
    assert_eq!(text(&first, "faixa-info"), "Artista 0000");
    assert!(has_label(
        &first.parent().unwrap(),
        "Disco 0000, Artista 0000, 3 faixas"
    ));
    assert!(has_label(&window.grid, "Biblioteca, 100 álbuns."));
    assert!(!is_selectable(&first.parent().unwrap()));
    pump(context, 1500);
    let (made, _) = copies();
    assert!((5..80).contains(&made), "{made} copies for what is on the screen");

    // an album: its songs in their order, and the keyboard on the first
    window.open(1);
    assert!(window.list.is_mapped() && !window.grid.is_mapped());
    let titles = ["Faixa 0001.1", "Faixa 0001.2", "Faixa 0001.3"];
    assert_eq!(ui.biblioteca.titles(), titles);
    assert!(window.says("Disco 0001") && window.says("3 faixas · 3 min"));
    let row = window.focus();
    assert_eq!(text(&row, "faixa-titulo"), titles[0]);
    assert!(has_label(&row, "1, Faixa 0001.1, Artista 0001, 1:00"));
    // and out of it: the keyboard is on its card
    assert!(window.press(ui.biblioteca.root(), gtk::gdk::Key::Escape));
    pump(context, 500);
    assert!(window.grid.is_mapped());
    assert_eq!(text(&window.focus(), "faixa-titulo"), "Disco 0001");
    // the arrows go from card to card
    for (arrow, to) in [("Right", "Disco 0002"), ("Left", "Disco 0001")] {
        window.arrow(arrow);
        pump(context, 200);
        assert_eq!(text(&window.focus(), "faixa-titulo"), to, "{arrow}");
    }
    window.arrow("Down");
    pump(context, 200);
    let below = text(&window.focus(), "faixa-titulo");
    assert!(below.as_str() > "Disco 0002", "{below}");
    window.arrow("Up");
    pump(context, 200);
    // the space opens what the keyboard is on
    assert!(window.press(&window.grid, gtk::gdk::Key::space));
    pump(context, 500);
    assert_eq!(ui.biblioteca.titles(), titles);

    // Alt and the left arrow go back too, and the arrow alone does not
    use gtk::gdk::{Key, ModifierType};
    assert!(!window.press(ui.biblioteca.root(), Key::Left));
    assert!(window.list.is_mapped());
    assert!(window.press_with(ui.biblioteca.root(), Key::Left, ModifierType::ALT_MASK));
    pump(context, 500);
    assert!(window.grid.is_mapped());
    assert_eq!(text(&window.focus(), "faixa-titulo"), "Disco 0001");
    // and so does the button that goes back, which goes away with the album
    window.open(1);
    let back = window.button("Voltar");
    assert!(back.grab_focus());
    back.emit_clicked();
    pump(context, 500);
    assert_eq!(text(&window.focus(), "faixa-titulo"), "Disco 0001");
    window.open(1);
    assert_eq!(text(&window.focus(), "faixa-titulo"), titles[0]);

    // more songs come while it is open: it stays, with its new one
    let mut more = songs.clone();
    more.push(song(music.path(), 1, 4));
    ui.biblioteca.show(more);
    wait(context, 20, "the new song is in it", || {
        ui.biblioteca
            .titles()
            .last()
            .is_some_and(|last| last == "Faixa 0001.4")
    });
    assert_eq!(text(&window.focus(), "faixa-titulo"), titles[0]);
    // a second disc comes: the songs that were there say theirs from now on
    let mut discs = songs.clone();
    for kept in discs.iter_mut().filter(|kept| kept.added == 1) {
        kept.song.disc = Some(1);
    }
    window.button("Voltar").emit_clicked();
    window.show(discs.clone());
    window.open(1);
    assert!(window.says("1") && !window.says("1-01"));
    let mut second = song(music.path(), 1, 5);
    second.song.disc = Some(2);
    discs.push(second);
    ui.biblioteca.show(discs);
    wait(context, 20, "the second disc", || window.says("2-05"));
    assert!(window.says("1-01"), "the first is of the first disc");

    // and when the album is no longer there, the albums are, with the keyboard on them if it was on the album
    let without: Vec<_> = songs.iter().filter(|kept| kept.added != 1).cloned().collect();
    assert!(window.focus().is_ancestor(ui.biblioteca.root()));
    ui.biblioteca.show(without.clone());
    let back = || window.grid.is_mapped() && window.grid.model().unwrap().n_items() == 99;
    wait(context, 20, "the albums are back", back);
    pump(context, 500);
    assert!(window.focus().is_ancestor(&window.grid));

    // all the songs go, or their albums, with the keyboard in an album: it goes to what there is to do then
    ui.biblioteca.tell(koema_onda::indexer::Report::default());
    for (left, to) in [(0, "Abrir arquivos…"), (3, "Álbuns")] {
        ui.biblioteca.show(songs.clone());
        wait(context, 20, "the albums are back", || {
            window.grid.is_mapped() && window.grid.model().unwrap().n_items() == 100
        });
        window.open(1);
        let mut rest = songs[..left].to_vec();
        rest.iter_mut().for_each(|kept| kept.song.album.clear());
        ui.biblioteca.show(rest);
        pump(context, 700);
        assert_eq!(window.focus(), window.button(to), "{left} songs left");
        // and it says why there is nothing, the title and the words under it
        let (title, hint) = match ui.biblioteca.empty_says() {
            Some(both) => both,
            None => (
                "Nenhum álbum".into(),
                "As músicas sem nome de álbum ficam em Faixas.".into(),
            ),
        };
        assert!(
            !hint.is_empty() && window.says(&title) && window.says(&hint),
            "{title}: {hint}"
        );
    }

    // the same from a card
    for (left, to) in [(0, "Abrir arquivos…"), (3, "Álbuns")] {
        ui.biblioteca.show(songs.clone());
        wait(context, 20, "the albums are back", || {
            window.grid.is_mapped() && window.grid.model().unwrap().n_items() == 100
        });
        window.grid.grab_focus();
        assert!(window.focus().is_ancestor(&window.grid));
        let mut rest = songs[..left].to_vec();
        rest.iter_mut().for_each(|kept| kept.song.album.clear());
        ui.biblioteca.show(rest.clone());
        pump(context, 700);
        assert_eq!(window.focus(), window.button(to), "{left} songs left");
    }
    // and from what is not on the screen when there are no songs: the buttons above them, and a song
    for at in ["Faixas", "Álbuns", "Ordenar", "a song"] {
        ui.biblioteca.show(songs.clone());
        wait(context, 20, "the buttons are back", || {
            all_widgets(&ui.window).iter().any(|widget| {
                widget.is::<gtk::MenuButton>()
                    && widget.is_mapped()
                    && widget.is_ancestor(ui.biblioteca.root())
            })
        });
        pump(context, 300);
        let widget: gtk::Widget = match at {
            "Ordenar" => all_widgets(&ui.window)
                .into_iter()
                .find(|widget| {
                    widget.is::<gtk::MenuButton>()
                        && widget.is_mapped()
                        && widget.is_ancestor(ui.biblioteca.root())
                })
                .unwrap(),
            "a song" => {
                window.button("Faixas").emit_clicked();
                pump(context, 500);
                all_widgets(&ui.window)
                    .into_iter()
                    .find(|widget| {
                        widget.css_name() == "row"
                            && widget.is_mapped()
                            && widget.is_ancestor(ui.biblioteca.root())
                    })
                    .unwrap()
            }
            _ => window.button(at).upcast(),
        };
        assert!(widget.grab_focus(), "{at}");
        let held = window.focus();
        assert!(held == widget || held.is_ancestor(&widget), "{at}");
        ui.biblioteca.show(Vec::new());
        pump(context, 700);
        assert_eq!(window.focus(), window.button("Abrir arquivos…"), "from {at}");
    }
    ui.biblioteca.show(songs.clone());
    wait(context, 20, "the buttons are back", || {
        all_widgets(&ui.window)
            .iter()
            .any(|widget| widget.is::<gtk::MenuButton>() && widget.is_mapped())
    });
    window.button("Álbuns").emit_clicked();
    // but a button of the page that stays keeps it
    ui.biblioteca.show(songs.clone());
    wait(context, 20, "the albums are back", || window.grid.is_mapped());
    let stays = window.button("Faixas");
    assert!(stays.grab_focus());
    let mut rest = songs[..3].to_vec();
    rest.iter_mut().for_each(|kept| kept.song.album.clear());
    ui.biblioteca.show(rest);
    wait(context, 20, "there are no albums", || window.says("Nenhum álbum"));
    pump(context, 300);
    assert_eq!(window.focus(), stays);

    // but not if the person is in another page, or in another place of the window
    for page in [Page::Settings, Page::Biblioteca] {
        ui.show(Page::Biblioteca);
        window.show(songs.clone());
        window.open(1);
        ui.show(page);
        drawn(&ui.window, context);
        let elsewhere = all_widgets(&ui.window).into_iter().find(|widget| {
            widget.is::<gtk::Button>()
                && widget.is_mapped()
                && widget.is_sensitive()
                && !widget.is_ancestor(ui.biblioteca.root())
                && widget.grab_focus()
        });
        let elsewhere = elsewhere.expect("another button");
        assert_eq!(window.focus(), elsewhere);
        ui.biblioteca.show(without.clone());
        wait(context, 20, "the album is gone", || {
            window.grid.model().unwrap().n_items() == 99
        });
        pump(context, 500);
        assert_eq!(
            window.focus(),
            elsewhere,
            "{page:?}: the keyboard stays where it was"
        );
        assert_eq!(window.grid.is_mapped(), page == Page::Biblioteca);
    }
    ui.show(Page::Biblioteca);
    pump(context, 500);

    // an album out of reach is dimmed, and does not play
    let mut some: Vec<_> = songs.iter().take(6).cloned().collect();
    some.iter_mut().take(3).for_each(|kept| kept.song.away = true);
    ui.biblioteca.show(some.clone());
    wait(context, 20, "the first is dimmed", || {
        window.grid.model().unwrap().n_items() == 2
            && window.card("Disco 0000").has_css_class("faixa-ausente")
    });
    window.open(0);
    assert!(!window.button("Tocar").is_sensitive());
    window.button("Voltar").emit_clicked();

    // with no name of an album there is none, and it says where the songs are
    some.iter_mut().for_each(|kept| kept.song.album.clear());
    ui.biblioteca.show(some);
    wait(context, 20, "it says that there are none", || {
        window.says("Nenhum álbum")
    });

    // an album plays from its first song to its last with no gap, in the place of the Fila, which can be had back
    let folder = temp();
    let samples = |at: usize| vec![1000 * (at as i16 + 1); RATE as usize / 2 + at * 7];
    let album: Vec<_> = (0..3)
        .map(|at| {
            let mut kept = song(folder.path(), 7, at + 1);
            kept.song.sound = path_in(&folder, &format!("{at}.wav"));
            write_wav(&kept.song.sound, RATE as u32, &samples(at));
            kept
        })
        .collect();
    let own = path_in(&folder, "0.wav");
    let mut mine = koema_onda::track::Track::from_path(&own);
    mine.title = "Minha".into();
    player.append(vec![mine]);
    ui.biblioteca.show(album);
    wait(context, 20, "the album is there", || {
        window.grid.is_mapped() && window.grid.model().unwrap().n_items() == 1
    });
    window.open(0);
    heard.clear();
    window.button("Tocar").emit_clicked();
    assert_eq!(window.fila(), ["Faixa 0007.1", "Faixa 0007.2", "Faixa 0007.3"]);
    assert_eq!(ui.biblioteca.said().as_deref(), Some("A Fila foi trocada."));
    wait(context, 20, "it plays to its end", || {
        player.state() == State::Stopped
    });
    let left = heard.left();
    let begins = left.iter().position(|sample| *sample != 0).expect("it was heard");
    let whole: Vec<i16> = (0..3).flat_map(samples).collect();
    let end = (begins + whole.len()).min(left.len());
    assert!(
        left[begins..end] == whole,
        "every sample, one song right after the other"
    );
    window.button("Desfazer").emit_clicked();
    assert_eq!(window.fila(), ["Minha"]);

    // in the exclusive mode too: the device is opened once, and gets every sample of the three
    let device = Device::default();
    let made = device.clone();
    player.set_output_factory(move |_| Box::new(made.clone()));
    player.configure_exclusive(
        Settings {
            device: Some("test_file".into()),
            dop: false,
        },
        None,
    );
    choose_exclusive(ui);
    window.button("Tocar").emit_clicked();
    wait(context, 20, "the warning is on the screen", || {
        ui.warning().is_some()
    });
    ui.warning().unwrap().go.emit_clicked();
    let whole: Vec<u8> = whole
        .iter()
        .flat_map(|sample| [*sample, *sample])
        .flat_map(i16::to_le_bytes)
        .collect();
    wait(context, 20, "the album ends", || {
        let given: usize = device.0.lock().unwrap().iter().map(Vec::len).sum();
        given >= whole.len() && player.state() == State::Stopped
    });
    let openings = device.0.lock().unwrap().clone();
    assert_eq!(openings.len(), 1, "one stream for the whole album");
    assert!(
        openings[0] == whole,
        "{} of {} bytes",
        openings[0].len(),
        whole.len()
    );
    choose_shared(ui);

    // a thousand albums: the window does not wait for them, and what they take is limited
    let big = temp();
    let songs = library(big.path(), 1000);
    window.button("Voltar").emit_clicked();
    ui.biblioteca.show(songs.clone());
    wait(context, 60, "the thousand are there", || {
        window.grid.model().unwrap().n_items() == 1000
    });
    drawn(&ui.window, context);
    let before = memory();
    let place = window
        .grid
        .parent()
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap()
        .vadjustment();
    let mut longest = Duration::ZERO;
    // how high the grid is, it says better as it makes its cards
    let bottom = || place.upper() - place.page_size();
    for step in 1..=300 {
        place.set_value(bottom() * f64::from(step) / 300.0);
        let until = Instant::now() + Duration::from_millis(33);
        while Instant::now() < until {
            let turn = Instant::now();
            context.iteration(false);
            longest = longest.max(turn.elapsed());
        }
    }
    let reached = Instant::now();
    wait(context, 20, "the last covers come first", || {
        place.set_value(bottom());
        let at_the_end = window
            .cards()
            .iter()
            .any(|card| text(card, "faixa-titulo") == "Disco 0998");
        at_the_end && window.has_cover("Disco 0998")
    });
    let (waited, (count, disk), after) = (reached.elapsed(), copies(), memory());
    println!(
        "a thousand albums scrolled in 10 s: longest turn {longest:?}, last cover after {waited:?}, memory {before} to {after} MB, {count} copies of {} kB in all",
        disk / 1024
    );
    assert!(longest < Duration::from_millis(500), "{longest:?}");
    assert!(after < before + 150, "{before} to {after} MB");
    assert!(disk < 64 << 20);

    // an album that is opened while the songs are being put in order never has the list that was on its way: the
    // first row would play another song
    ui.biblioteca.show(songs);
    pump(context, 20);
    window.grid.emit_by_name::<()>("activate", &[&5u32]);
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        context.iteration(false);
        assert_eq!(
            ui.biblioteca.titles().len(),
            3,
            "the songs are those of the album"
        );
    }
}
