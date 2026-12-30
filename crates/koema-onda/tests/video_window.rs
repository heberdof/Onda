//! The window with a video: the page that takes the window and gives it back, the controls over the
//! picture and the rule that hides them, full screen, the keys, and the request to the session not to
//! let the screen go idle. All on GTK's own private display: nothing of this machine's screen, bus or
//! session is touched. Broadway is not a Wayland session: what it cannot show is said where the checks
//! stop short of it (for the screen kept awake, that Onda asks GTK, and what GTK answers).
//!
//! One test function: GTK lives in one thread, and this binary has one display.

mod common;

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::{Player, State},
    ui::{Page, Ui},
};

fn make_clip(dir: &tempfile::TempDir, seconds: f64) -> PathBuf {
    for format in [VIDEO_FORMATS[1], VIDEO_FORMATS[0]] {
        let path = path_in(dir, &format!("clip.{}", format.extension));
        if try_make_video(&path, format, seconds, true).is_ok() {
            return path;
        }
    }
    panic!("no format to make a video in");
}

#[test]
fn the_video_takes_the_window_and_gives_it_back_with_controls_that_come_and_go() {
    setup();
    // SAFETY: nothing else is running yet in this process.
    unsafe { std::env::set_var("GSETTINGS_BACKEND", "memory") };
    let broadway = Broadway::start(37);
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
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let (audio, sound) = sink();
    let player = Player::new(audio).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1000, 700);
    ui.window.present();
    pump(&context, 600);

    let dir = temp();
    let (a, b) = (path_in(&dir, "a.wav"), path_in(&dir, "b.wav"));
    write_wav(&a, 44100, &vec![800; 44100]);
    write_wav(&b, 44100, &vec![-800; 44100 * 3]);
    let clip = make_clip(&dir, 40.0);
    let header_shown = |ui: &Ui| ui.header_shown();

    // music, then a video, then music: the window follows
    ui.open_paths(&[a.clone(), clip.clone(), b.clone()], true);
    wait_opened(&ui);
    wait(&context, 20, "the files are read", || {
        pump(&context, 50);
        player
            .tracks()
            .iter()
            .all(|t| t.duration.is_some() || t.problem.is_some())
    });
    assert!(
        player.tracks().iter().all(|t| t.problem.is_none()),
        "{:?}",
        player.tracks()
    );
    assert!(
        player.tracks()[1].video && !player.tracks()[0].video,
        "the probe knows which has a picture"
    );
    assert_eq!(
        ui.current_page(),
        Page::Fila,
        "music: the window shows what it showed"
    );
    assert!(ui.bar.root.is_mapped());
    assert!(
        !ui.is_keeping_awake(),
        "no request for the screen while music plays"
    );
    wait(&context, 20, "the video starts", || {
        pump(&context, 20);
        player.current() == Some(1) && ui.current_page() == Page::Video
    });
    // the page: the frame on its own, no bar below, no side bar, the Moldura still there in a window
    pump(&context, 500);
    assert!(
        !ui.bar.root.is_mapped(),
        "the control bar, with the Sinal and the exclusive mode's button, is not on the video page"
    );
    assert!(!ui.bar.signal.is_mapped());
    assert!(header_shown(&ui), "in a window the Moldura stays");
    // the picture reached the GTK 4 sink: it knows the size of the frames it was given
    wait(&context, 20, "a frame reaches the sink of the window", || {
        pump(&context, 20);
        ui.video.picture_size().is_some()
    });
    assert_eq!(ui.video.picture_size(), Some((VIDEO_WIDTH, VIDEO_HEIGHT)));
    // the screen is asked to stay awake, through GTK (idle), and the request ends and begins with the playing
    assert!(ui.is_keeping_awake(), "Onda asks while a video plays");
    // GTK on this display (Broadway) has no way to ask: it says so with a cookie of 0. What it does on a
    // Wayland session is not shown here
    assert_eq!(
        ui.awake_cookie(),
        Some(0),
        "Broadway has no idle inhibition to give"
    );
    // paused, it stops asking; playing again, it asks again
    player.pause();
    assert!(!ui.is_keeping_awake(), "paused: it stops asking");
    assert_eq!(ui.current_page(), Page::Video, "a paused video keeps the window");
    player.play();
    assert!(ui.is_keeping_awake(), "playing again: it asks again");

    // the controls: shown by a sign, gone after three seconds of rest, the pointer with them
    let t0 = Instant::now();
    ui.video.activity_at(t0);
    assert!(ui.video.controls_shown() && !ui.video.pointer_hidden());
    ui.video.tick_at(t0 + Duration::from_millis(2900));
    assert!(ui.video.controls_shown(), "not yet");
    ui.video.tick_at(t0 + Duration::from_secs(3));
    assert!(!ui.video.controls_shown(), "gone by themselves");
    assert!(ui.video.pointer_hidden(), "and the cursor of the widget is none");
    ui.video.activity_at(t0 + Duration::from_secs(10));
    assert!(
        ui.video.controls_shown() && !ui.video.pointer_hidden(),
        "a sign brings both back"
    );
    // a key is a sign too
    ui.video.tick_at(t0 + Duration::from_secs(13));
    assert!(!ui.video.controls_shown());
    ui.press_key(gtk::gdk::Key::Shift_L, gtk::gdk::ModifierType::empty());
    assert!(ui.video.controls_shown(), "a key press shows them");
    // never gone while the pointer rests on them, nor while paused
    let t1 = Instant::now();
    ui.video.hold_at(true, t1);
    ui.video.tick_at(t1 + Duration::from_secs(60));
    assert!(ui.video.controls_shown(), "held by the pointer");
    ui.video.hold_at(false, t1 + Duration::from_secs(60));
    player.pause();
    ui.video.tick_at(t1 + Duration::from_secs(600));
    assert!(ui.video.controls_shown(), "paused");
    player.play();
    // the controls name themselves for the screen reader and do what they say
    assert_eq!(player.state(), State::Playing);
    ui.video.play.emit_clicked();
    assert_eq!(player.state(), State::Paused, "the button pauses");
    ui.video.play.emit_clicked();
    assert_eq!(player.state(), State::Playing, "and plays");

    // the bar over the picture is the bar of the window: the same controls, the same list of the mode,
    // here saying that the sound of a video goes through the shared mode
    let bar = &ui.video.bar;
    assert!(
        [
            &bar.repeat,
            &bar.back,
            &bar.previous,
            &bar.play,
            &bar.next,
            &bar.forward,
            &bar.shuffle
        ]
        .iter()
        .all(|b| b.is_mapped()),
        "the middle controls are over the video"
    );
    assert!(
        (bar.volume.is_mapped() || bar.volume_button.is_mapped())
            && bar.fullscreen.is_mapped()
            && bar.mini.is_mapped()
    );
    // a video always plays in the shared mode: no Sinal dot over it, and the settings say so
    assert!(!bar.signal.is_visible());
    assert_centred(bar, "over the video");
    let mut labels = Vec::new();
    let mut stack = vec![ui.settings.root.clone().upcast::<gtk::Widget>()];
    while let Some(widget) = stack.pop() {
        if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            labels.push(label.text().to_string());
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            stack.push(c.clone());
            child = c.next_sibling();
        }
    }
    assert!(
        labels
            .iter()
            .any(|t| t.contains("O vídeo toca sempre pelo modo compartilhado.")),
        "the settings say the video goes through the shared mode: {labels:?}"
    );
    // ten seconds on and back, by the buttons of the bar over the video
    let here = player.position().unwrap();
    bar.forward.emit_clicked();
    pump(&context, 500);
    assert!(
        player.position().unwrap().abs_diff(here + 10_000_000_000) < 1_500_000_000,
        "ten seconds on: {here} to {:?}",
        player.position()
    );
    bar.back.emit_clicked();
    pump(&context, 500);
    assert!(
        player.position().unwrap().abs_diff(here) < 1_500_000_000,
        "and back"
    );
    // the small window with the video: the picture, and the way back; the video goes on
    bar.mini.emit_clicked();
    pump(&context, 600);
    assert!(ui.is_mini() && !ui.window.is_visible());
    assert_eq!(
        player.state(),
        State::Playing,
        "the video goes on in the small window"
    );
    ui.leave_mini();
    pump(&context, 600);
    assert!(ui.window.is_visible() && !ui.is_mini());
    assert_eq!(ui.current_page(), Page::Video);

    // Tab goes through the controls over the picture, in order: the way back, the progress, the middle,
    // the mode, the volume, full screen, the small window
    ui.video.activity_at(Instant::now());
    GtkWindowExt::set_focus(&ui.window, None::<&gtk::Widget>);
    pump(&context, 400);
    let mut reached = Vec::new();
    for _ in 0..40 {
        ui.window.child_focus(gtk::DirectionType::TabForward);
        if let Some(focus) = GtkWindowExt::focus(&ui.window) {
            reached.push(focus);
        }
    }
    let in_order = [
        ui.video.back.upcast_ref::<gtk::Widget>(),
        bar.position.upcast_ref(),
        bar.repeat.upcast_ref(),
        bar.back.upcast_ref(),
        bar.previous.upcast_ref(),
        bar.play.upcast_ref(),
        bar.next.upcast_ref(),
        bar.forward.upcast_ref(),
        bar.shuffle.upcast_ref(),
        bar.volume.upcast_ref(),
        bar.fullscreen.upcast_ref(),
        bar.mini.upcast_ref(),
    ];
    let places: Vec<usize> = in_order
        .iter()
        .map(|widget| {
            reached
                .iter()
                .position(|w| w == *widget || w.is_ancestor(*widget))
                .unwrap_or_else(|| panic!("the keyboard does not reach {widget:?}"))
        })
        .collect();
    assert!(
        places.windows(2).all(|pair| pair[0] < pair[1]),
        "Tab goes through the controls over the video in order: {places:?}"
    );

    // the keys: space, the arrows, F and F11 and Esc (a button that has the focus takes the space bar itself)
    ui.video.root.grab_focus();
    let none = gtk::gdk::ModifierType::empty();
    ui.press_key(gtk::gdk::Key::space, none);
    assert_eq!(player.state(), State::Paused, "space pauses");
    ui.press_key(gtk::gdk::Key::space, none);
    assert_eq!(player.state(), State::Playing, "and plays");
    let volume = player.volume();
    ui.press_key(gtk::gdk::Key::Down, none);
    assert!(player.volume() < volume, "down lowers the volume");
    ui.press_key(gtk::gdk::Key::Up, none);
    assert!((player.volume() - volume).abs() < 1e-6, "up raises it");
    let before = player.position().unwrap();
    ui.press_key(gtk::gdk::Key::Right, none);
    pump(&context, 300);
    assert!(
        player.position().unwrap() >= before + 4_000_000_000,
        "right moves five seconds on"
    );
    ui.press_key(gtk::gdk::Key::Left, none);
    pump(&context, 300);
    assert!(
        player.position().unwrap() < before + 4_000_000_000,
        "left moves five seconds back"
    );

    // full screen: by the button, by the keys, by the double click; Esc leaves
    assert!(!ui.wants_fullscreen());
    ui.video.fullscreen.emit_clicked();
    pump(&context, 800);
    // Broadway has no full screen to give: the window itself never reports it. What is shown is that
    // Onda asked and changed what it shows
    println!(
        "after the button, the window itself says full screen: {}",
        ui.window.is_fullscreen()
    );
    assert!(ui.wants_fullscreen(), "Onda asked for full screen");
    assert!(
        !header_shown(&ui),
        "in full screen only the frame stays: the Moldura goes"
    );
    ui.press_key(gtk::gdk::Key::Escape, none);
    pump(&context, 800);
    assert!(!ui.wants_fullscreen(), "Esc leaves");
    assert!(header_shown(&ui), "and the Moldura is back");
    ui.press_key(gtk::gdk::Key::F11, none);
    pump(&context, 800);
    assert!(ui.wants_fullscreen(), "F11 enters");
    ui.press_key(gtk::gdk::Key::F11, none);
    pump(&context, 800);
    assert!(!ui.wants_fullscreen(), "F11 leaves");
    ui.press_key(gtk::gdk::Key::f, none);
    pump(&context, 800);
    assert!(ui.wants_fullscreen(), "F enters");
    ui.video.double_clicked();
    pump(&context, 800);
    assert!(!ui.wants_fullscreen(), "a double click leaves");
    ui.video.double_clicked();
    pump(&context, 800);
    assert!(ui.wants_fullscreen(), "and enters");
    ui.press_key(gtk::gdk::Key::Escape, none);
    pump(&context, 800);
    assert!(!ui.wants_fullscreen());

    // the way back leaves the video playing; "Reproduzindo agora" brings the video back
    ui.video.back.emit_clicked();
    assert_eq!(ui.current_page(), Page::Fila);
    assert_eq!(player.state(), State::Playing, "the video plays on");
    assert!(ui.is_keeping_awake(), "and the screen stays awake");
    ui.show(Page::Agora);
    assert_eq!(ui.current_page(), Page::Video, "for a video, that is the video");
    // the video ends, the music follows: back to what the window showed before the video (the Fila)
    player.next();
    wait(&context, 10, "the music takes the window back", || {
        pump(&context, 20);
        ui.current_page() == Page::Fila && player.current() == Some(2)
    });
    assert!(ui.bar.root.is_mapped(), "the control bar is back");
    assert!(!ui.is_keeping_awake(), "music: no request");
    assert!(sound.frames() > 0);
    // from "Reproduzindo agora" the window goes back to it
    ui.show(Page::Agora);
    player.play_index(1);
    pump(&context, 600);
    assert_eq!(ui.current_page(), Page::Video);
    player.next();
    pump(&context, 600);
    assert_eq!(ui.current_page(), Page::Agora, "what it showed before");
    // the end of the Fila: nothing plays, nothing is asked
    player.stop();
    pump(&context, 300);
    assert!(!ui.is_keeping_awake(), "stopped: no request");
}
