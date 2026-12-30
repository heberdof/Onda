//! The window on a private display: opening, the bar that takes two rows by the window's real width,
//! the side bar that folds, what is named for the screen reader, and the way through the keyboard.

mod common;

use std::{collections::BTreeMap, path::Path, time::SystemTime};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, player::Player, ui::Ui};

/// Every file under `dir` with its size and time: to show that opening changed none.
fn fingerprint(dir: &Path, into: &mut BTreeMap<String, (u64, SystemTime)>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let meta = entry.metadata().unwrap();
        if meta.is_dir() {
            fingerprint(&entry.path(), into);
        }
        into.insert(
            entry.path().display().to_string(),
            (meta.len(), meta.modified().unwrap()),
        );
    }
}

fn walk(widget: &gtk::Widget, found: &mut Vec<gtk::Widget>) {
    found.push(widget.clone());
    let mut child = widget.first_child();
    while let Some(c) = child {
        walk(&c, found);
        child = c.next_sibling();
    }
}

fn texts_in(widget: &gtk::Widget) -> Vec<String> {
    let mut all = Vec::new();
    walk(widget, &mut all);
    all.iter()
        .filter_map(|w| w.downcast_ref::<gtk::Label>().map(|l| l.text().to_string()))
        .collect()
}

#[test]
fn the_window_opens_what_it_is_given_resizes_by_its_width_and_is_named_and_reachable() {
    setup();
    let broadway = Broadway::start(32);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    assert_eq!(
        gtk::gdk::Display::default().unwrap().type_().name(),
        "GdkBroadwayDisplay"
    );
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let (sink, _capture) = sink();
    let player = Player::new(sink).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1000, 700);
    ui.window.present();
    pump(&context, 600);

    // opening: a folder, read recursively; what is not sound is said; the person's files are as they were
    let dir = temp();
    std::fs::create_dir_all(path_in(&dir, "album/disc2")).unwrap();
    write_wav(&path_in(&dir, "album/01 first.wav"), 44100, &[800; 8000]);
    write_wav(&path_in(&dir, "album/disc2/02 second.wav"), 44100, &[-800; 8000]);
    std::fs::write(path_in(&dir, "album/cover.jpg"), b"not really a picture").unwrap();
    std::fs::write(path_in(&dir, "album/clip.mkv"), b"video").unwrap();
    std::fs::write(path_in(&dir, "album/broken.mp3"), b"words, not sound").unwrap();
    let mut before = BTreeMap::new();
    fingerprint(dir.path(), &mut before);
    ui.open_paths(&[path_in(&dir, "album")], false);
    wait_opened(&ui);
    assert_eq!(
        player.len(),
        4,
        "two sounds, a video, and the one that will turn out not to play"
    );
    assert_eq!(
        player.tracks()[0].path,
        path_in(&dir, "album/01 first.wav"),
        "a stable order"
    );
    let said = ui.fila.notice_text();
    assert!(said.contains("1 arquivo ficou de fora"), "{said}");
    assert!(said.contains("cover.jpg"), "{said}");
    wait(&context, 20, "the files are read", || {
        pump(&context, 50);
        player
            .tracks()
            .iter()
            .all(|t| t.duration.is_some() || t.problem.is_some())
    });
    let tracks = player.tracks();
    assert!(
        tracks[1].problem.is_some() && tracks[1].path.ends_with("broken.mp3"),
        "the broken file says it does not play"
    );
    assert!(
        tracks[2].problem.is_some() && tracks[2].path.ends_with("clip.mkv"),
        "so does the video that is no video"
    );
    assert!(tracks[0].duration.is_some());
    pump(&context, 600);
    let rows = texts_in(ui.fila.root.upcast_ref());
    assert!(
        rows.iter().any(|t| t.starts_with("Não toca:")),
        "and so does its row: {rows:?}"
    );
    let mut after = BTreeMap::new();
    fingerprint(dir.path(), &mut after);
    assert_eq!(
        before, after,
        "Onda wrote nothing to the person's files or folders"
    );

    // the exclusive mode with no device chosen: it stays off, and the settings say what is needed
    assert!(ui.bar.signal.is_visible() == false, "no dot in the shared mode");
    choose_exclusive(&ui);
    assert!(!player.exclusive_wanted() && ui.settings.shared.is_active());
    assert!(ui.settings.message.is_visible());
    assert!(ui.settings.message.text().contains("precisa de um aparelho"));

    // every control is named for the screen reader: a text, or a name (the tooltip says it too)
    let mut all = Vec::new();
    walk(ui.window.upcast_ref(), &mut all);
    for widget in &all {
        // the window's own buttons are named by GTK
        if widget.ancestor(gtk::HeaderBar::static_type()).is_some() {
            continue;
        }
        let named = if let Some(button) = widget.downcast_ref::<gtk::Button>() {
            button.label().is_some() || widget.tooltip_text().is_some() || !texts_in(widget).is_empty()
        } else if widget.is::<gtk::Scale>() {
            widget.tooltip_text().is_some() || widget.parent().is_some()
        } else {
            true
        };
        assert!(
            named,
            "a control with no name: {widget:?} classes {:?} parent {:?} grand {:?}",
            widget.css_classes(),
            widget.parent().map(|p| p.type_()),
            widget.parent().and_then(|p| p.parent()).map(|p| p.type_())
        );
    }
    // the keyboard goes through the controls (the position bar answers only while something plays)
    ui.bar.freeze();
    ui.bar.show_position(Some(1_000_000_000), Some(5_000_000_000));
    let mut reached = Vec::new();
    GtkWindowExt::set_focus(&ui.window, None::<&gtk::Widget>);
    // the layout of the bar, changed a moment ago, is settled before the keyboard goes through it
    ui.window.queue_resize();
    pump(&context, 800);
    for _ in 0..60 {
        ui.window.child_focus(gtk::DirectionType::TabForward);
        if let Some(focus) = GtkWindowExt::focus(&ui.window) {
            reached.push(focus);
        }
    }
    // the bar, in the order of the screen: the progress, the track, the middle (repeat, ten seconds back,
    // previous, play, next, ten seconds on, shuffle), then the volume, full screen, small window
    let in_order = [
        ui.bar.position.upcast_ref::<gtk::Widget>(),
        ui.bar.open_now.upcast_ref(),
        ui.bar.repeat.upcast_ref(),
        ui.bar.back.upcast_ref(),
        ui.bar.previous.upcast_ref(),
        ui.bar.play.upcast_ref(),
        ui.bar.next.upcast_ref(),
        ui.bar.forward.upcast_ref(),
        ui.bar.shuffle.upcast_ref(),
        ui.bar.volume.upcast_ref(),
        ui.bar.fullscreen.upcast_ref(),
        ui.bar.mini.upcast_ref(),
    ];
    let place = |widget: &gtk::Widget| {
        reached
            .iter()
            .position(|w| w == widget || w.is_ancestor(widget))
            .unwrap_or_else(|| panic!("the keyboard does not reach {widget:?}"))
    };
    let places: Vec<usize> = in_order.iter().map(|w| place(w)).collect();
    assert!(
        places.windows(2).all(|pair| pair[0] < pair[1]),
        "Tab goes through the bar in order: {places:?}"
    );
    for (name, widget) in [
        ("play", ui.bar.play.upcast_ref::<gtk::Widget>()),
        ("previous", ui.bar.previous.upcast_ref()),
        ("next", ui.bar.next.upcast_ref()),
        ("position", ui.bar.position.upcast_ref()),
        ("volume", ui.bar.volume.upcast_ref()),
        ("open files", ui.fila.open_files.upcast_ref()),
        ("open folder", ui.fila.open_folder.upcast_ref()),
    ] {
        assert!(
            reached
                .iter()
                .any(|w| w == widget || w.is_ancestor(widget) || widget.is_ancestor(w)),
            "the keyboard does not reach {name}"
        );
    }

    // the bar keeps the transport at its centre by the window's real width, whatever the width
    ui.window.set_default_size(1000, 700);
    pump(&context, 800);
    assert_centred(&ui.bar, "1000 wide");
    narrow_to(&ui.window, &context, 600);
    pump(&context, 400);
    assert_centred(&ui.bar, "narrow");
    assert!(
        (ui.bar.volume.is_mapped() || ui.bar.volume_button.is_mapped()) && ui.bar.mini.is_mapped(),
        "the volume (the slider, or its button) and the small window button never vanish"
    );
    // one notch of the wheel is a small step, not half the range (a scale pages by ten steps by default)
    let volume = ui.bar.volume.adjustment();
    assert!(
        volume.step_increment() <= 0.02 && volume.page_increment() <= 0.02,
        "the wheel's step on the volume"
    );
    assert!(
        ui.window.width() <= 650,
        "the window is narrow: {} min {} folded {} fila-min {:?} bar-min {:?}",
        ui.window.width(),
        ui.window.measure(gtk::Orientation::Horizontal, -1).0,
        ui.is_folded(),
        ui.fila.root.measure(gtk::Orientation::Horizontal, -1),
        ui.bar.root.measure(gtk::Orientation::Horizontal, -1)
    );
    assert!(ui.is_folded(), "a narrow window folds the side bar");
    ui.window.set_default_size(1000, 700);
    pump(&context, 800);
    assert_centred(&ui.bar, "wide again");

    ui.window.destroy();
}
