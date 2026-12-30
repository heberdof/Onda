//! The section "Biblioteca" of the settings, as a person uses it: with the mouse, with the keyboard and with a screen
//! reader. On a private display, no window on any real screen, no sound. The folders are the test's own.

mod common;
mod names;
mod widgets;

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use common::*;
use gtk::{gio, prelude::*};
use gtk4 as gtk;
use koema_onda::{
    config, folders,
    library::{Library, Presence},
    look::Look,
    player::{Player, State},
    track::Track,
    ui::{ANNOUNCED, Page, Ui},
};
use names::{has_description, has_label};
use widgets::{list_of, walk};

/// The rows: the name of each folder, what is under it, and its button.
fn rows(ui: &Ui) -> Vec<(String, String, gtk::Button)> {
    let mut all = Vec::new();
    walk(ui.folders.root().upcast_ref(), &mut all);
    let button = |widget: gtk::Widget| widget.downcast::<gtk::Button>().ok();
    let removes = all
        .into_iter()
        .filter_map(button)
        .filter(|one| one.label().as_deref() == Some("Retirar"));
    let line = |remove: gtk::Button| {
        let mut inside = Vec::new();
        walk(&remove.parent().unwrap(), &mut inside);
        let mut texts = inside
            .into_iter()
            .filter(|widget| widget.has_css_class("linha-titulo") || widget.has_css_class("linha-nota"))
            .map(|widget| widget.downcast::<gtk::Label>().unwrap().text().to_string());
        (texts.next().unwrap(), texts.next().unwrap(), remove)
    };
    removes.map(line).collect()
}

/// What is under the names, with `at` cut from the paths.
fn abouts(ui: &Ui, at: &str) -> Vec<String> {
    let abouts = rows(ui).into_iter();
    abouts
        .map(|(_, about, _)| about.replacen(&format!("{at}/"), "", 1))
        .collect()
}

/// The label of a kind that is in sight.
fn seen(ui: &Ui, class: &str) -> Option<gtk::Label> {
    let mut all = Vec::new();
    walk(ui.folders.root().upcast_ref(), &mut all);
    all.into_iter()
        .find(|widget| widget.has_css_class(class) && widget.is_mapped())
        .map(|widget| widget.downcast().unwrap())
}

#[test]
fn the_folders_are_seen_added_and_taken_out_in_the_settings() {
    setup();
    unsafe { std::env::set_var("GTK_A11Y", "test") };
    let broadway = Broadway::start(117);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gio::Cancellable>).ok();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    let context = glib::MainContext::default();

    let all = temp();
    let at = |path: &str| all.path().join(path);
    let (music, songs, away) = (at("Music"), at("disk/Discos"), at("disk2/Shows"));
    let (rio, settings) = (songs.join("Rio"), at("settings"));
    for folder in [&music, &rio, &at("home"), &settings.join("onda")] {
        fs::create_dir_all(folder).unwrap();
    }
    let tone = |path: PathBuf| make_tone(&path, FORMATS[0], 5.0, 440, "");
    let name = |name: &str| format!("{name}.{}", FORMATS[0].extension);
    tone(music.join(name("a")));
    tone(songs.join(name("b")));
    tone(rio.join(name("c")));
    let file = settings.join("onda/config.toml");
    let write = |folders: &[&PathBuf]| {
        fs::write(&file, format!("[library]\nfolders = {folders:?}\n")).unwrap();
    };
    write(&[&music, &away]);
    let page = &ui.biblioteca;
    page.set_settings_home(&settings);
    let (data, home, list) = (at("data"), at("home"), settings.clone());
    let start = move || folders::follow(&data, &home, &list);
    page.follow(Some(music.clone()), start.clone());
    ui.window.set_default_size(1000, 700);
    ui.window.present();
    ui.show(Page::Settings);

    let top = all.path().display().to_string();
    let until = |what: &str, wanted: &[&str]| {
        let end = Instant::now() + Duration::from_secs(30);
        while abouts(&ui, &top) != wanted {
            assert!(Instant::now() < end, "{what}: {:?}", abouts(&ui, &top));
            pump(&context, 50);
        }
    };
    // the message in sight, whether it is of something done, and what was told of it
    let said = |what: &str| {
        let text =
            || seen(&ui, "mensagem").map(|label| (label.text().to_string(), label.has_css_class("calma")));
        wait(&context, 30, what, || !ANNOUNCED.with_borrow(Vec::is_empty));
        let told = ANNOUNCED.take();
        let (text, calm) = text().expect("a message is in sight");
        assert_eq!(told, std::slice::from_ref(&text), "{what}");
        (text, calm)
    };
    let chosen = |folder: &PathBuf| ui.folders.chosen(Ok(gio::File::for_path(folder)));
    let missing = "Não encontrada agora. Se está num disco, conecte-o.";
    let away_line = format!("disk2/Shows · {missing}");

    until("both are told", &["Music · 1 arquivo", &away_line]);
    let shown = rows(&ui);
    assert_eq!([&*shown[0].0, &*shown[1].0], ["Music", "Shows"]);
    let button = &shown[1].2;
    let does = "Retirar “Shows” da biblioteca";
    assert_eq!(button.tooltip_text().as_deref(), Some(does));
    assert!(has_label(button, does));
    assert!(has_description(button, &shown[1].1));
    assert!(seen(&ui, "mensagem").is_none());
    ANNOUNCED.take();

    // one comes; while its files are read the rows that were there are the same ones
    chosen(&songs);
    assert_eq!(said("it came"), ("“Discos” entrou na biblioteca.".into(), true));
    let same = rows(&ui)[0].2.clone();
    until(
        "its files are read",
        &["Music · 1 arquivo", &away_line, "disk/Discos · 2 arquivos"],
    );
    ANNOUNCED.take();
    assert_eq!(rows(&ui)[0].2, same, "nothing was drawn again");
    // and one whose disk goes says so with the page open
    fs::rename(at("disk"), at("aside")).unwrap();
    let gone = format!("disk/Discos · {missing}");
    until("its disk went", &["Music · 1 arquivo", &away_line, &gone]);
    fs::rename(at("aside"), at("disk")).unwrap();
    until(
        "and came back",
        &["Music · 1 arquivo", &away_line, "disk/Discos · 2 arquivos"],
    );
    ANNOUNCED.take();
    assert_eq!(config::library_folders(&settings).unwrap().unwrap().list.len(), 3);

    // the keyboard goes through each button, in the order they are seen
    assert!(ui.settings.shared.grab_focus());
    let mut reached = Vec::new();
    for _ in 0..12 {
        ui.window.child_focus(gtk::DirectionType::TabForward);
        if let Some(button) = gtk::prelude::GtkWindowExt::focus(&ui.window).and_downcast::<gtk::Button>()
            && button.is_ancestor(ui.folders.root())
        {
            reached.push(button.label().unwrap().to_string());
        }
    }
    assert_eq!(reached, ["Retirar", "Retirar", "Retirar", "Adicionar pasta…"]);

    // what does not come, and why
    ui.settings.root.vadjustment().set_value(0.0);
    chosen(&rio);
    let within = "“Rio” já é lida com a pasta “Discos”.";
    assert_eq!(said("it is read already"), (within.into(), false));
    wait(&context, 10, "the message comes into sight", || {
        let place = seen(&ui, "mensagem")
            .unwrap()
            .compute_bounds(&ui.settings.root)
            .unwrap();
        place.y() >= 0.0 && place.y() + place.height() <= ui.settings.root.height() as f32
    });
    chosen(&glib::home_dir());
    let whole = "O Onda não lê a pasta pessoal inteira. Escolha uma pasta dentro dela.";
    assert_eq!(said("the home"), (whole.into(), false));
    ui.folders
        .chosen(Err(glib::Error::new(gtk::DialogError::Failed, "no portal")));
    let chooser = "A caixa de escolher pastas não abriu.";
    assert_eq!(said("no chooser"), (chooser.into(), false));
    ui.folders.chosen(Ok(gio::File::for_uri("sftp://host/songs")));
    let elsewhere = "1 item não está neste computador e ficou de fora.";
    assert_eq!(said("not here"), (elsewhere.into(), false));
    // a chooser that was closed says nothing
    ui.folders
        .chosen(Err(glib::Error::new(gtk::DialogError::Dismissed, "closed")));
    pump(&context, 200);
    assert_eq!(seen(&ui, "mensagem").unwrap().text(), elsewhere);
    assert_eq!(rows(&ui).len(), 3);

    // the missing one leaves with the keyboard on it: the next takes its place, and the keyboard is there
    let leaves = rows(&ui)[1].2.clone();
    assert!(leaves.grab_focus());
    ANNOUNCED.take();
    leaves.emit_clicked();
    let gone = "“Shows” saiu da biblioteca. Nenhum arquivo foi apagado.";
    assert_eq!(said("it left"), (gone.into(), true));
    until("two stay", &["Music · 1 arquivo", "disk/Discos · 2 arquivos"]);
    assert!(rows(&ui)[1].2.is_focus());

    // its songs are in the Fila, and one of them plays: the folder leaves, and the Fila is as it was, to the end
    let titles =
        |tracks: Vec<Track>| -> Vec<String> { tracks.into_iter().map(|track| track.title).collect() };
    ui.show(Page::Biblioteca);
    wait(&context, 30, "the songs are there", || {
        page.titles() == ["a", "b", "c"]
    });
    // their disk came back above, and the page may still show them out of reach: one of those does not play
    let list = list_of(&ui.window, true);
    wait(&context, 30, "none is out of reach", || {
        let mut all = Vec::new();
        walk(list.upcast_ref(), &mut all);
        list.observe_children().n_items() >= 3
            && !all.iter().any(|widget| widget.has_css_class("faixa-ausente"))
    });
    list.emit_by_name::<()>("activate", &[&1u32]);
    wait(&context, 30, "it plays", || player.position() > Some(0));
    ui.show(Page::Settings);
    ANNOUNCED.take();
    rows(&ui)[1].2.emit_clicked();
    wait(&context, 30, "its songs leave the page", || {
        page.titles() == ["a"]
    });
    let now = || {
        (
            titles(player.tracks()),
            player.current_track().unwrap().title,
            player.state(),
        )
    };
    let fila = ["a", "b", "c"].map(str::to_owned).to_vec();
    assert_eq!(now(), (fila.clone(), "b".into(), State::Playing));
    wait(&context, 30, "the next one of the folder", || {
        player.current_track().unwrap().title == "c"
    });
    wait(&context, 30, "it plays too", || player.position() > Some(1));
    assert_eq!(now(), (fila.clone(), "c".into(), State::Playing));
    assert!(player.tracks().iter().all(|track| track.failure.is_none()));
    chosen(&songs);
    wait(&context, 30, "they come back", || {
        page.titles() == ["a", "b", "c"]
    });
    assert_eq!(titles(player.tracks()), fila);
    player.stop();
    pump(&context, 2500);

    // the one a folder of the list is in leaves, and comes back
    write(&[&rio, &songs]);
    ui.folders.refresh();
    assert!(seen(&ui, "mensagem").is_none(), "the page was opened again");
    ANNOUNCED.take();
    rows(&ui)[0].2.emit_clicked();
    let still = "“Rio” saiu da lista, mas continua sendo lida com a pasta “Discos”.";
    assert_eq!(said("still read"), (still.into(), true));
    // and the outer one put in after it: both are there
    write(&[&music, &rio]);
    ui.folders.refresh();
    page.follow(None, start.clone());
    until(
        "the inner one alone",
        &["Music · 1 arquivo", "disk/Discos/Rio · 1 arquivo"],
    );
    wait(&context, 30, "and only the songs of the two", || {
        page.titles() == ["a", "c"]
    });
    ANNOUNCED.take();
    chosen(&songs);
    assert_eq!(
        said("the outer one"),
        ("“Discos” entrou na biblioteca.".into(), true)
    );
    // the page puts its songs in order away from the window, and shows them after the count; looked at on every turn
    // of the loop, so that a song twice for a moment is seen
    let wanted = [
        "Music · 1 arquivo",
        "disk/Discos/Rio · 1 arquivo",
        "disk/Discos · 2 arquivos",
    ];
    wait(&context, 30, "both are in the list, and every song", || {
        let songs = page.titles();
        assert!(
            songs.windows(2).all(|two| two[0] != two[1]),
            "a song is there twice: {songs:?}"
        );
        abouts(&ui, &top) == wanted && songs == ["a", "b", "c"]
    });

    // a list with something in it that is not understood: it is told, and no song leaves, also with the button
    fs::write(&file, format!("[library]\nfolders = [{music:?}, {songs:?}, 3]\n")).unwrap();
    page.follow(None, start.clone());
    wait(&context, 30, "all are there", || page.titles() == ["a", "b", "c"]);
    ANNOUNCED.take();
    ui.folders.refresh();
    let part = format!(
        "O Onda não entendeu uma parte da lista de pastas no arquivo {}. As outras pastas são lidas. Até o arquivo ser \
         corrigido, nenhuma música sai da biblioteca. Corrija o arquivo e abra o Onda de novo.",
        file.display()
    );
    assert_eq!(said("a part"), (part.clone(), false));
    let discos = rows(&ui)[1].2.clone();
    assert_eq!(
        discos.tooltip_text().as_deref(),
        Some("Retirar “Discos” da biblioteca")
    );
    discos.emit_clicked();
    assert_eq!(said("it stays"), (part.clone(), false));
    assert_eq!(rows(&ui).len(), 1);
    assert!(fs::read_to_string(&file).unwrap().contains('3'));
    let stay = |what: &str| {
        // the reading that began ends, and Onda is opened again
        for _ in 0..2 {
            pump(&context, 3000);
            assert_eq!(page.titles(), ["a", "b", "c"], "{what}");
            page.follow(None, start.clone());
        }
        page.close();
        let known = Library::open(&at("data")).unwrap().known().unwrap();
        let here = known.iter().filter(|one| one.presence == Presence::Here);
        assert_eq!(here.count(), 3, "{what}: {known:?}");
        page.follow(None, start.clone());
    };
    stay("taken out of a list not all understood");
    // but for the song of a file that the person deleted: it is of no use
    tone(music.join(name("d")));
    wait(&context, 30, "one more comes", || {
        page.titles() == ["a", "b", "c", "d"]
    });
    fs::remove_file(music.join(name("d"))).unwrap();
    wait(&context, 30, "and leaves with its file", || {
        page.titles() == ["a", "b", "c"]
    });

    // a file that cannot be read, or is not understood at all, is left as it is, and so are the songs
    for (text, begins) in [
        (None, "O Onda não conseguiu ler o arquivo"),
        (
            Some("[library]\nfolders = 3\n"),
            "O Onda não entendeu a lista de pastas no arquivo",
        ),
    ] {
        fs::remove_file(&file).unwrap();
        match text {
            Some(text) => fs::write(&file, text).unwrap(),
            None => std::os::unix::fs::symlink(at("away/config.toml"), &file).unwrap(),
        }
        ANNOUNCED.take();
        ui.folders.refresh();
        let (said, calm) = said(begins);
        assert!(
            said.starts_with(&format!("{begins} {}.", file.display())) && !calm,
            "{said}"
        );
        page.follow(None, start.clone());
        stay(begins);
    }
    fs::remove_file(&file).unwrap();
    write(&[&music]);
    ui.folders.refresh();
    assert!(seen(&ui, "mensagem").is_none(), "the file was put right");
    page.follow(None, start.clone());
    wait(&context, 30, "and only its songs", || page.titles() == ["a"]);
    write(&[&songs]);
    ui.folders.refresh();

    // a file that is not understood is left as it is, and so is the list
    let good = fs::read_to_string(&file).unwrap();
    // a reading that ended now would look at the list too, and say so
    page.close();
    fs::write(&file, "this is not [toml").unwrap();
    chosen(&music);
    let (text, calm) = said("the file has an error");
    assert!(text.starts_with("O arquivo de configurações do Onda tem um erro") && !calm);
    fs::write(&file, good).unwrap();

    // and the last one: the keyboard goes to the button that adds
    ui.folders.refresh();
    let last = rows(&ui)[0].2.clone();
    assert!(last.grab_focus());
    ANNOUNCED.take();
    last.emit_clicked();
    said("the last one");
    assert!(rows(&ui).is_empty());
    let none = seen(&ui, "linha-config").unwrap().text();
    assert_eq!(
        none,
        "Nenhuma pasta. Adicione uma para o Onda encontrar suas músicas."
    );
    let focus = gtk::prelude::GtkWindowExt::focus(&ui.window).and_downcast::<gtk::Button>();
    assert_eq!(focus.unwrap().label().as_deref(), Some("Adicionar pasta…"));
    assert!(music.join(name("a")).exists() && songs.join(name("b")).exists());
    page.close();
}
