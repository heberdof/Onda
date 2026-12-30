//! What the row of a cut song says when the Fila of the last session comes back, and when its disk goes and comes.

mod common;
mod names;
mod widgets;

use std::cell::RefCell;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    library::{KeptFila, Library},
    look::Look,
    player::{Player, State},
    track::Track,
    ui::Ui,
};
use names::has_label;
use widgets::{fila_lines, walk};

const CUT: &str = "O arquivo está danificado ou incompleto.";
const AWAY: &str = "Não encontrada agora. Se está num disco, conecte-o.";

/// The line under the title of a row.
fn second(ui: &Ui, at: usize) -> Option<String> {
    let mut inside = Vec::new();
    walk(fila_lines(&ui.window).get(at)?, &mut inside);
    let words = inside.iter().filter_map(|one| one.downcast_ref::<gtk::Label>());
    let texts: Vec<_> = words.map(|label| label.text().to_string()).collect();
    let title = texts.iter().position(|text| text.starts_with("Song "))?;
    texts.get(title + 1).cloned()
}

#[test]
fn a_cut_song_that_comes_back_says_it_once_it_is_read_and_again_after_its_disk_was_away() {
    setup();
    // SAFETY: the one test of this binary; nothing else reads the environment meanwhile.
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    let broadway = Broadway::start(188);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let home = temp();
    let [disk, other, away] = ["disk", "other", "away"].map(|name| home.path().join(name));
    std::fs::create_dir(&disk).unwrap();
    std::fs::create_dir(&other).unwrap();
    let tracks = ["whole.flac", "disk/cut.flac", "other/cut.wav"].map(|name| {
        let path = home.path().join(name);
        let format = if name.ends_with("wav") {
            FORMATS[1]
        } else {
            FORMATS[0]
        };
        make_tone(&path, format, 4.0, 440, "title=\\\"Song x\\\",artist=Ana");
        if name.contains("cut") {
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_len(file.metadata().unwrap().len() / 2).unwrap();
        }
        Track {
            title: "Song x".into(),
            artist: "Ana".into(),
            duration: Some(4_000_000_000),
            of_library: true,
            ..Track::from_path(&path)
        }
    });
    let fila = KeptFila {
        tracks: tracks.into(),
        current: Some(0),
        ..KeptFila::default()
    };
    Library::open(home.path()).unwrap().keep_fila(&fila, 1).unwrap();

    // the disk of the third song is not connected when Onda opens
    std::fs::rename(&other, &away).unwrap();
    let (audio, heard) = sink();
    let player = Player::new(audio).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    let _keeper = ui.keep_fila(home.path());
    // every line that the rows of the two cut songs have had
    let had = RefCell::new([Vec::<String>::new(), Vec::new()]);
    let look = || {
        for (at, had) in had.borrow_mut().iter_mut().enumerate() {
            had.extend(second(&ui, at + 1).filter(|said| had.last() != Some(said)));
        }
        [1, 2].map(|at| second(&ui, at).unwrap_or_default())
    };
    wait(&context, 20, "the first is read, the other is away", || {
        look() == [CUT, AWAY]
    });
    std::fs::rename(&away, &other).unwrap();
    wait(&context, 20, "the disk is there", || look() == [CUT, CUT]);
    assert_eq!(
        *had.borrow(),
        [vec!["Ana", CUT], vec![AWAY, "Ana", CUT]],
        "whose it is until it is read"
    );
    let row = |at: usize| fila_lines(&ui.window)[at].parent().unwrap();
    assert!(has_label(&row(1), &format!("2. Song x Ana. {CUT}")));
    let silent = || {
        assert_ne!(player.state(), State::Playing);
        assert_eq!((heard.frames(), ui.fila.notice_text().as_str()), (0, ""));
    };
    silent();

    // a disk that goes with Onda open is known of when its song is to play
    std::fs::rename(&disk, &away).unwrap();
    player.play_index(1);
    wait(&context, 20, "it is not found", || look()[0] == AWAY);
    assert!(has_label(&row(1), &format!("2. Song x Ana. {AWAY}")));
    player.stop();
    pump(&context, 3000);
    assert_eq!(look()[0], AWAY);
    std::fs::rename(&away, &disk).unwrap();
    wait(&context, 20, "it is cut again", || look()[0] == CUT);
    assert!(had.borrow()[0].ends_with(&[AWAY.into(), CUT.into()]));
    assert!(has_label(&row(1), &format!("2. Song x Ana. {CUT}")));
}
