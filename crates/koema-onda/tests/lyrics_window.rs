//! The words of the song in "Reproduzindo agora", from the `.lrc` file beside it: the line in evidence is the one
//! being sung, in the two modes. A private Broadway display, no window on any real screen, no sound.

mod common;
mod names;
mod widgets;

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    config::Settings,
    look::Look,
    lyrics,
    player::{Player, State},
    ui::{Page, Ui},
};
use names::has_label;
use onda_exclusivo::{Capabilities, DeviceError, DeviceFormat, Output, Sample, Sink, Written};
use widgets::*;

/// A device that takes the sound at the speed it is heard at.
#[derive(Clone, Default)]
struct Device(Arc<AtomicBool>);

impl Output for Device {
    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        Ok(Capabilities {
            samples: vec![Sample::S16],
            rates: vec![44100],
            channels: vec![2],
            dsd: vec![],
        })
    }
    fn open(&mut self, _: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        self.0.store(true, Ordering::Relaxed);
        Ok(Box::new(self.clone()))
    }
}

impl Sink for Device {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        let frames = frames.len() / 4;
        std::thread::sleep(Duration::from_secs_f64(frames as f64 / 44100.0));
        Ok(Written {
            frames,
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

struct Scene {
    ui: Ui,
    player: Player,
    context: glib::MainContext,
    dir: tempfile::TempDir,
}

impl Scene {
    /// A song of `seconds` with these words beside it.
    fn song(&self, name: &str, seconds: usize, words: Option<&str>) -> PathBuf {
        let path = path_in(&self.dir, name);
        write_wav(&path, 44100, &vec![300; 44100 * seconds]);
        if let Some(words) = words {
            std::fs::write(path.with_extension("lrc"), words).unwrap();
        }
        path
    }

    fn open(&self, songs: &[PathBuf]) {
        self.player.clear();
        self.ui.open_paths(songs, false);
        wait_opened(&self.ui);
        wait(&self.context, 20, "the songs are read", || {
            self.player.tracks().iter().all(|track| track.duration.is_some())
        });
        self.ui.show(Page::Agora);
        pump(&self.context, 600);
    }

    fn all<T: IsA<gtk::Widget>>(&self, class: &str) -> Vec<T> {
        let all = all_widgets(&self.ui.window).into_iter();
        all.filter(|widget| widget.has_css_class(class))
            .filter_map(|widget| widget.downcast().ok())
            .collect()
    }

    fn list(&self) -> gtk::ListBox {
        self.all("letra").remove(0)
    }

    fn scroll(&self) -> gtk::Adjustment {
        let around = self.list().ancestor(gtk::ScrolledWindow::static_type()).unwrap();
        around.downcast::<gtk::ScrolledWindow>().unwrap().vadjustment()
    }

    /// The lines in evidence.
    fn sung(&self) -> Vec<String> {
        let rows: Vec<gtk::ListBoxRow> = self.all("letra-atual");
        rows.iter().map(words_of).collect()
    }

    /// Follows the song for some seconds: the line in evidence is always the one of the place, give or take the turn
    /// of the window that draws it.
    fn follow(&self, seconds: u64, how: &str) -> Vec<String> {
        let track = self.player.current_track().unwrap();
        let lines = lyrics::lines(&track.lyrics.unwrap());
        let mut seen: Vec<String> = Vec::new();
        let end = std::time::Instant::now() + Duration::from_secs(seconds);
        while std::time::Instant::now() < end {
            while self.context.iteration(false) {}
            let place = self.player.position().unwrap_or(0);
            let near = |by: i64| {
                let sung = lyrics::sung(&lines, place as i64 + by * 1_000_000);
                sung.map(|(first, _)| lines[first].text.clone())
            };
            let shown = self.sung();
            assert!(shown.len() < 2, "{how}: {shown:?}");
            let shown = shown.into_iter().next();
            assert!(
                [near(0), near(-400)].contains(&shown),
                "{how}, at {place}: {shown:?}, and not {:?}",
                near(0)
            );
            if let Some(shown) = shown.filter(|shown| seen.last() != Some(shown)) {
                seen.push(shown);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        seen
    }
}

fn words_of(row: &gtk::ListBoxRow) -> String {
    let mut all = Vec::new();
    walk(row.upcast_ref(), &mut all);
    let label = all.iter().find_map(|widget| widget.downcast_ref::<gtk::Label>());
    label.map(|label| label.text().to_string()).unwrap_or_default()
}

/// One line each half second from the first, for thirty of them.
fn thirty() -> String {
    let line = |at: usize| format!("[00:{:02}.{}0]Linha {at}\n", at / 2, at % 2 * 5);
    (1..=30).map(line).collect()
}

const PLAIN: &str = "[ar:Marina Calado]\nPrimeira linha\n\nOutra linha\n";

/// GTK opens once in a process: all of it is in one test.
#[test]
fn the_words_of_the_song_follow_it() {
    setup();
    // the test backend of the toolkit keeps what each widget says to a screen reader
    // SAFETY: nothing else is running yet in this process.
    unsafe { std::env::set_var("GTK_A11Y", "test") };
    let broadway = Broadway::start(111);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1280, 800);
    ui.window.present();
    let context = glib::MainContext::default();
    pump(&context, 500);
    let s = Scene {
        ui,
        player,
        context,
        dir: temp(),
    };
    other_words_with_the_page_closed(&s);
    follows_the_song(&s);
    brings_the_line_to_the_middle(&s);
    leaves_who_reads_alone(&s);
    a_line_and_its_translation(&s);
    lines_that_do_not_fit(&s);
    many_words(&s);
    without_times(&s);
    without_words(&s);
    long_words_at_every_size(&s);
    in_the_exclusive_mode(&s);
}

fn follows_the_song(s: &Scene) {
    let song = s.song("cantada.wav", 16, Some(&thirty()));
    s.open(&[song]);
    assert_eq!(s.sung(), [""; 0], "nothing is sung yet");
    assert!(!s.ui.lyrics_wait(), "and nothing waits for it");
    s.player.play();
    let seen = s.follow(3, "playing");
    assert_eq!(seen[..4], ["Linha 1", "Linha 2", "Linha 3", "Linha 4"]);

    s.player.seek(10_200_000_000);
    pump(&s.context, 300);
    let after = s.follow(1, "after a seek").remove(0);
    assert!(["Linha 20", "Linha 21"].contains(&&after[..]), "{after}");
    s.player.pause();
    wait(&s.context, 5, "it pauses", || s.player.state() == State::Paused);
    pump(&s.context, 200);
    let still = s.sung();
    assert_eq!(still.len(), 1);
    assert!(!s.ui.lyrics_wait(), "nothing wakes in the pause");
    pump(&s.context, 1500);
    assert_eq!(s.sung(), still);
    s.player.seek(5_100_000_000);
    pump(&s.context, 300);
    assert_eq!(s.sung(), ["Linha 10"], "a seek in the pause");
    s.player.play();
    s.follow(1, "after the pause");

    s.ui.show(Page::Fila);
    pump(&s.context, 600);
    assert!(!s.ui.lyrics_wait(), "nothing wakes for a page that is not seen");
    pump(&s.context, 1000);
    s.ui.show(Page::Agora);
    pump(&s.context, 400);
    s.follow(1, "back to the page");
    s.player.stop();
    pump(&s.context, 300);
    assert!(!s.ui.lyrics_wait());

    // what a screen reader has: the list by the name of the song, and each line by its words
    let list = s.list();
    assert!(has_label(&list, "cantada"));
    let row = list.row_at_index(4).unwrap();
    assert!(has_label(&row, "Linha 5") && row.is_focusable() && !row.gets_focus_on_click());
}

impl Scene {
    /// Goes to a line far away and tells where the list stops. The private display draws about once a second.
    fn goes_to(&self, seconds: u64, line: &str) -> f64 {
        self.player.seek(seconds * 1_000_000_000 + 100_000_000);
        wait(&self.context, 5, line, || self.sung() == [line]);
        pump(&self.context, 3500);
        self.scroll().value()
    }

    /// Where the list is with the line in evidence in its middle.
    fn middle(&self) -> f64 {
        let rows: Vec<gtk::ListBoxRow> = self.all("letra-atual");
        let place = rows[0].compute_bounds(&self.list()).unwrap();
        f64::from(place.y() + place.height() / 2.0) - self.scroll().page_size() / 2.0
    }
}

fn brings_the_line_to_the_middle(s: &Scene) {
    s.player.play();
    wait(&s.context, 5, "it plays", || s.player.state() == State::Playing);
    s.player.pause();
    pump(&s.context, 500);
    assert_eq!(s.goes_to(1, "Linha 2"), 0.0);
    let far = s.goes_to(8, "Linha 16");
    assert!(
        far > 100.0 && (far - s.middle()).abs() < 2.0,
        "{far}: {}",
        s.middle()
    );

    // with no animations it is there at the first frame that is drawn
    let settings = gtk::Settings::default().unwrap();
    settings.set_gtk_enable_animations(false);
    let places = Rc::new(RefCell::new(Vec::new()));
    let seen = places.clone();
    let id = s
        .scroll()
        .connect_value_changed(move |scroll| seen.borrow_mut().push(scroll.value()));
    let near = s.goes_to(6, "Linha 12");
    s.scroll().disconnect(id);
    assert_eq!(*places.borrow(), [near], "it does not slide");
    assert!((near - s.middle()).abs() < 2.0);
    settings.set_gtk_enable_animations(true);
}

fn leaves_who_reads_alone(s: &Scene) {
    // the list goes back to its start by hand
    s.scroll().set_value(0.0);
    assert_eq!(s.goes_to(8, "Linha 16"), 0.0, "the person has just scrolled");
    pump(&s.context, 1000);
    assert!(s.goes_to(9, "Linha 18") > 100.0, "later it follows again");

    let row = s.list().row_at_index(0).unwrap();
    assert!(row.grab_focus());
    pump(&s.context, 5000);
    let before = s.scroll().value();
    assert_eq!(
        s.goes_to(8, "Linha 16"),
        before,
        "somebody reads with the keyboard"
    );
    assert!(row.has_focus(), "and is left where they are");
    s.ui.bar.play.grab_focus();
    s.player.stop();
}

fn a_line_and_its_translation(s: &Scene) {
    let line = |at: usize| format!("[00:{at:02}]Linha {at}\n[00:{at:02}]Line {at}\n");
    let song = s.song("duas.wav", 30, Some(&(1..29).map(line).collect::<String>()));
    s.open(&[song]);
    s.player.play();
    wait(&s.context, 10, "it plays", || s.player.state() == State::Playing);
    s.player.pause();
    wait(&s.context, 10, "both in evidence", || {
        s.player.seek(15_100_000_000);
        pump(&s.context, 300);
        s.sung() == ["Linha 15", "Line 15"]
    });
    let both = || {
        let place = |at| {
            let row = s.list().row_at_index(at).unwrap();
            row.compute_bounds(&s.list()).unwrap()
        };
        let middle = place(28).union(&place(29)).center().y();
        (f64::from(middle) - s.scroll().value() - s.scroll().page_size() / 2.0).abs() < 2.0
    };
    wait(&s.context, 10, "both in the middle", both);
    s.player.seek(20_100_000_000);
    pump(&s.context, 300);
    assert_eq!(s.sung(), ["Linha 20", "Line 20"], "and both leave");
    s.player.stop();
}

fn lines_that_do_not_fit(s: &Scene) {
    // twenty before, and then a hundred at one time
    let before: String = (1..21).map(|at| format!("[00:{at:02}]Linha {at}\n")).collect();
    let together: String = (1..101).map(|at| format!("[00:25]Junta {at}\n")).collect();
    s.open(&[s.song("juntas.wav", 30, Some(&(before + &together)))]);
    s.player.play();
    wait(&s.context, 10, "it plays", || s.player.state() == State::Playing);
    s.player.pause();
    wait(&s.context, 10, "all in evidence", || {
        s.player.seek(26_000_000_000);
        pump(&s.context, 300);
        s.sung().len() == 100
    });
    wait(&s.context, 10, "from the first of them", || {
        let first = s.list().row_at_index(20).unwrap();
        let top = f64::from(first.compute_bounds(&s.list()).unwrap().y());
        top > 0.0 && (top - s.scroll().value()).abs() < 2.0
    });
    s.player.stop();
}

fn other_words_with_the_page_closed(s: &Scene) {
    let songs = [
        s.song("antes.wav", 2, Some("Uma\nDuas\nTrês\n")),
        s.song("depois.wav", 2, Some("[00:00.10]Quatro\n[00:01.90]Cinco\n")),
    ];
    s.open(&songs);
    let words = || {
        let rows = (0..).map_while(|at| s.list().row_at_index(at));
        rows.map(|row| words_of(&row)).collect::<Vec<_>>()
    };
    wait(&s.context, 5, "the first ones", || {
        words() == ["Uma", "Duas", "Três"]
    });
    s.ui.show(Page::Fila);
    pump(&s.context, 600);
    s.player.next();
    pump(&s.context, 600);
    s.ui.show(Page::Agora);
    pump(&s.context, 600);
    assert_eq!(words(), ["Quatro", "Cinco"]);
    s.player.stop();
}

/// How long the window waits for the words of a song, at the most that is shown.
fn many_words(s: &Scene) {
    let many: String = (0..2000)
        .map(|at| format!("[{:02}:{:02}]Linha {at}\n", at / 60, at % 60))
        .collect();
    let long = "letra ".repeat(100_000 / 6);
    for (what, name, words) in [
        ("the most lines", "muitas.wav", many),
        ("a line of 100,000 letters", "comprida.wav", long),
    ] {
        let began = std::time::Instant::now();
        let lines = lyrics::lines(&words).len();
        let parsed = began.elapsed();
        let song = s.song(name, 2, Some(&words));
        s.open(&[song.with_file_name("cantada.wav")]);
        s.ui.show(Page::Fila);
        s.player.clear();
        s.ui.open_paths(&[song], false);
        wait_opened(&s.ui);
        pump(&s.context, 1500);
        let rows = s.list().observe_children().n_items();
        assert_eq!(rows, 0, "a page that is not seen makes no line");
        let end = std::time::Instant::now() + Duration::from_secs(4);
        let turn = std::time::Instant::now();
        s.ui.show(Page::Agora);
        let mut longest = turn.elapsed();
        let rows = s.list().observe_children().n_items();
        assert!((1..=50).contains(&rows), "{rows} at once");
        while std::time::Instant::now() < end {
            let turn = std::time::Instant::now();
            s.context.iteration(false);
            longest = longest.max(turn.elapsed());
        }
        assert_eq!(s.list().observe_children().n_items() as usize, lines);
        println!("{what} ({lines}): read in {parsed:?}, the longest turn of the window {longest:?}");
    }
}

fn without_times(s: &Scene) {
    let more: String = (1..60).map(|at| format!("E mais uma, a {at}\n")).collect();
    let song = s.song("solta.wav", 3, Some(&format!("{PLAIN}{more}")));
    s.open(&[song]);
    s.player.play();
    pump(&s.context, 1500);
    assert_eq!(s.sung(), [""; 0]);
    assert!(!s.ui.lyrics_wait());
    let lines: Vec<String> = (0..4)
        .map(|at| words_of(&s.list().row_at_index(at).unwrap()))
        .collect();
    assert_eq!(lines, ["Primeira linha", "", "Outra linha", "E mais uma, a 1"]);
    assert!(s.list().row_at_index(61).is_some() && s.list().row_at_index(62).is_none());
    assert_eq!(s.scroll().value(), 0.0, "it stays where it is");
    assert!(s.scroll().upper() > s.scroll().page_size(), "and it scrolls");
    s.player.stop();
}

fn without_words(s: &Scene) {
    let songs = [s.song("muda.wav", 2, None), s.song("outra.wav", 2, Some(PLAIN))];
    s.open(&songs);
    let cover = || {
        let cover: Vec<gtk::Image> = s.all("agora-capa");
        let cover = cover.into_iter().find(|cover| cover.is_mapped()).unwrap();
        cover.compute_bounds(&s.ui.window).unwrap()
    };
    let middle = |at: gtk::graphene::Rect| at.x() + at.width() / 2.0;
    let half = s.ui.window.width() as f32 / 2.0;
    // the private display draws some turns later
    let alone = || !s.list().is_mapped() && (middle(cover()) - half).abs() < 1.0;
    let with_words = || s.list().is_mapped() && middle(cover()) < half - 200.0;
    wait(&s.context, 10, "the cover alone in the middle", alone);
    s.player.next();
    wait(&s.context, 10, "the words of the next song", with_words);
    s.player.previous();
    wait(&s.context, 10, "the cover alone again", alone);
}

/// What does not fit where the words of the song are: every line is whole, inside the list, and nothing beside it is
/// under it or out of the window.
fn does_not_fit(s: &Scene) -> Vec<String> {
    let mut found = Vec::new();
    let (width, height) = (s.ui.window.width() as f32, s.ui.window.height() as f32);
    let list = s.list();
    let around = list.ancestor(gtk::ScrolledWindow::static_type()).unwrap();
    let place = around.compute_bounds(&s.ui.window).unwrap();
    if place.height() < 90.0 {
        found.push(format!("the words have no room: {place:?}"));
    }
    for label in all_widgets(&s.ui.window) {
        let Some(label) = label
            .downcast_ref::<gtk::Label>()
            .filter(|label| label.is_mapped())
        else {
            continue;
        };
        let inside = label.is_ancestor(&list);
        let beside = label
            .ancestor(gtk::Box::static_type())
            .is_some_and(|its| its.has_css_class("agora-palavras"));
        if !(inside || beside) {
            continue;
        }
        let its = label.compute_bounds(&s.ui.window).unwrap();
        let (wide, high) = label.layout().pixel_size();
        if label.layout().is_ellipsized() || its.width() < wide as f32 || its.height() < high as f32 {
            found.push(format!("cut: {}", label.text()));
        }
        if its.x() < 0.0 || its.x() + its.width() > width || beside && its.y() + its.height() > height {
            found.push(format!("out of the window: {} {its:?}", label.text()));
        }
        if beside && its.intersection(&place).is_some() {
            found.push(format!("over the words: {} {its:?} {place:?}", label.text()));
        }
    }
    found
}

fn long_words_at_every_size(s: &Scene) {
    let long =
        "Uma linha bem comprida que não cabe numa janela estreita e por isso continua na linha de baixo";
    let words: String = (1..20)
        .map(|at| format!("[00:{at:02}.00]{long} {at}\n"))
        .collect();
    let name = "Um título comprido o bastante para precisar de mais de uma linha.wav";
    s.open(&[s.song(name, 20, Some(&words))]);
    s.player.play();
    s.player.seek(4_100_000_000);
    s.player.pause();
    for scale in [1.0, 1.1, 1.5] {
        let mut look = Look::new(true);
        look.text_scale = scale;
        s.ui.apply_look(&look);
        // the private display is 1024 wide: beside the cover in the first two sizes, and under it in the last
        for width in [1024, 620] {
            s.ui.window.set_default_size(width, 700);
            narrow_to(&s.ui.window, &s.context, width);
            let how = format!("{width} wide, text {scale}");
            // the private display draws when it can
            wait(&s.context, 10, &how, || {
                let under = s.list().compute_bounds(&s.ui.window).unwrap().x() < 100.0;
                under == (f64::from(s.ui.window.width()) < 900.0 * scale)
            });
            pump(&s.context, 1200);
            assert_eq!(does_not_fit(s), [""; 0], "{how}");
        }
    }
    s.ui.apply_look(&Look::new(true));
    s.ui.window.set_default_size(1280, 800);
    pump(&s.context, 700);
    s.player.stop();
}

fn in_the_exclusive_mode(s: &Scene) {
    let home = temp();
    s.player.set_settings_home(home.path().to_owned());
    let device = Device::default();
    let made = device.clone();
    s.player.set_output_factory(move |_| Box::new(made.clone()));
    let one = Settings {
        device: Some("test".into()),
        dop: false,
    };
    s.player.configure_exclusive(one, None);
    s.open(&[path_in(&s.dir, "cantada.wav")]);
    choose_exclusive(&s.ui);
    s.player.play();
    pump(&s.context, 300);
    s.ui.warning()
        .expect("the warning of the volume")
        .go
        .emit_clicked();
    wait(&s.context, 20, "the device plays", || {
        device.0.load(Ordering::Relaxed) && s.player.position().is_some_and(|at| at > 100_000_000)
    });
    s.ui.show(Page::Agora);
    pump(&s.context, 300);
    let seen = s.follow(3, "on the device");
    assert!(seen.len() > 3, "{seen:?}");
    s.player.seek(10_200_000_000);
    pump(&s.context, 400);
    let after = s.follow(1, "a seek on the device").remove(0);
    assert!(["Linha 20", "Linha 21"].contains(&&after[..]), "{after}");
    s.player.pause();
    pump(&s.context, 400);
    let still = s.sung();
    assert!(still.len() == 1 && !s.ui.lyrics_wait());
    pump(&s.context, 1200);
    assert_eq!(s.sung(), still);
    s.player.stop();
}
