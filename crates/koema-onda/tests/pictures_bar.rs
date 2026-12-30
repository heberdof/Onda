//! The new control bar, drawn to PNG files through GTK on its private display: with music, with a video,
//! in a narrow window, in the exclusive mode (the Sinal dot lit), the settings with the choice of the
//! mode, the full screen with music, the small window with music and with a video, and in English and
//! Spanish, in both themes.
//! A video and the covers are made by the test. No window opens on any real screen.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private
//! folder, which is removed at the end.

mod common;
mod widgets;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    config::Settings,
    look::Look,
    player::{Player, State},
    track::Track,
    ui::{Page, Ui},
};
use onda_exclusivo::{Capabilities, DeviceError, DeviceFormat, Output, Sample, Sink, Written};
use widgets::{SONGS, pictures_dir, player_with_songs, shoot};

// ---- a device of the test's own, as in the pictures of the exclusive mode ----

#[derive(Clone)]
struct Device(Capabilities, Arc<Mutex<Vec<u8>>>);
struct Writes(Device);

impl Output for Device {
    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        Ok(self.0.clone())
    }
    fn open(&mut self, _: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        Ok(Box::new(Writes(self.clone())))
    }
}

impl Sink for Writes {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        std::thread::sleep(Duration::from_millis(20));
        self.0.1.lock().unwrap().extend_from_slice(frames);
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

// ---- what the pictures show ----

/// A square cover that is not a plain colour, made by GStreamer.
fn make_cover(path: &Path, pattern: &str) {
    run_to_end(&format!(
        "videotestsrc pattern={pattern} num-buffers=1 ! video/x-raw,width=600,height=600 ! videoconvert ! pngenc ! filesink location={}",
        path.display()
    ));
}

/// A moving test pattern that says its own time, with a tone, in the first format this machine can make.
fn make_pattern(dir: &Path) -> PathBuf {
    let source = "videotestsrc pattern=ball background-color=0xff102a4d foreground-color=0xffe9b98a num-buffers=300 ! video/x-raw,width=1280,height=720,framerate=10/1 ! timeoverlay halignment=left valignment=center font-desc=\"Sans 28\" shaded-background=true";
    for format in [VIDEO_FORMATS[1], VIDEO_FORMATS[0]] {
        let path = dir.join(format!("O rio que muda de lugar.{}", format.extension));
        if try_make_video_from(&path, format, 30.0, true, source).is_ok() {
            return path;
        }
    }
    panic!("no format to make a video in");
}

/// The songs of `player` get covers, and the first is the current one.
fn with_covers(player: &Player, dir: &Path) {
    for (at, track) in player.tracks().iter().enumerate() {
        let cover = dir.join(format!("capa-{at}.png"));
        make_cover(
            &cover,
            [
                "smpte",
                "circular",
                "colors",
                "checkers-8",
                "pinwheel",
                "zone-plate",
            ][at % 6],
        );
        player.update(track.id, |t| t.cover = Some(cover));
    }
}

fn window(app: &gtk::Application, player: &Player, look: &Look, size: (i32, i32)) -> Ui {
    let ui = Ui::new(app, player, look);
    ui.bar.freeze();
    ui.window.set_default_size(size.0, size.1);
    ui.window.present();
    pump(&glib::MainContext::default(), 600);
    ui.bar.show_state(State::Playing);
    ui.bar.show_position(Some(83_000_000_000), Some(245_000_000_000));
    ui
}

fn compile_catalogues(into: &Path) {
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    for lang in ["en", "es"] {
        let dir = into.join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            std::process::Command::new("msgfmt")
                .args(["-o"])
                .arg(dir.join("koema-onda.mo"))
                .arg(po.join(format!("{lang}.po")))
                .status()
                .expect("msgfmt is installed")
                .success()
        );
    }
}

fn set_language(locale_dir: &Path, lang: &str) {
    // SAFETY: the one test of this binary; nothing else reads the environment meanwhile.
    unsafe {
        std::env::set_var("LC_ALL", "en_US.utf8");
        std::env::set_var("LANGUAGE", lang);
    }
    koema_onda::i18n::init(locale_dir);
}

/// The pointer is on the small window: its controls show.
fn pointer_on(ui: &Ui) {
    let controllers = ui.mini.window.child().unwrap().observe_controllers();
    let motion = (0..controllers.n_items())
        .filter_map(|n| controllers.item(n))
        .find_map(|c| c.downcast::<gtk::EventControllerMotion>().ok())
        .expect("the window listens to the pointer");
    motion.emit_by_name::<()>("enter", &[&40.0f64, &40.0f64]);
}

#[test]
fn the_new_bar_is_drawn_in_its_states() {
    setup();
    let broadway = Broadway::start(75);
    broadway.use_in_this_process();
    // SAFETY: the one test of this binary, before GTK starts.
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
        std::env::set_var("GSETTINGS_BACKEND", "memory");
    }
    gtk::init().expect("GTK starts on the private display");
    let nothing = std::env::temp_dir().join("onda-no-catalogues");
    koema_onda::i18n::init(&nothing);
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let out = pictures_dir();
    std::fs::create_dir_all(&out).unwrap();
    let work = temp();
    let w = work.path();
    let clip = make_pattern(w);
    let song = w.join("Farol de Papel.wav");
    write_wav(
        &song,
        44100,
        &(0..44100 * 6)
            .map(|a: u32| (a % 200) as i16 * 30 - 3000)
            .collect::<Vec<i16>>(),
    );
    let locales = temp();
    compile_catalogues(locales.path());

    let mut number = 0;
    let mut next = |what: &str, look: &str| {
        number += 1;
        out.join(format!("onda-barra-{number:02}-{what}-{look}.png"))
    };

    for (dark, look_name) in [(true, "escuro"), (false, "claro")] {
        let look = Look::new(dark);
        set_language(&nothing, "pt_BR");

        // 1. the bar with music: the cover, the middle with repeat and shuffle on, the rest
        let player = player_with_songs(6);
        with_covers(&player, w);
        player.set_repeat(koema_onda::player::Repeat::Queue);
        player.set_shuffle(true);
        let ui = window(&app, &player, &look, (1280, 800));
        pump(&context, 500);
        shoot(&ui.window, &context, &next("barra-com-musica", look_name));

        // 2. the same, in a narrow window: the controls stay at the centre, what does not fit gives way
        common::narrow_to(&ui.window, &context, 600);
        pump(&context, 500);
        assert_centred(&ui.bar, "narrow window");
        shoot(&ui.window, &context, &next("barra-em-janela-estreita", look_name));

        // 3. the full screen with music: "Reproduzindo agora" and the bar, nothing else
        ui.window.set_default_size(1600, 900);
        pump(&context, 800);
        ui.show(Page::Agora);
        ui.set_fullscreen(true);
        pump(&context, 800);
        assert!(ui.wants_fullscreen());
        shoot(&ui.window, &context, &next("tela-cheia-com-musica", look_name));
        ui.set_fullscreen(false);

        // 4. the small window with music, the pointer on it: the cover, the title, the controls over it
        ui.enter_mini();
        pump(&context, 800);
        pointer_on(&ui);
        pump(&context, 600);
        assert!(ui.mini.controls_shown(), "the pointer is on the small window");
        shoot(
            &ui.mini.window,
            &context,
            &next("janela-pequena-com-musica", look_name),
        );
        ui.leave_mini();
        ui.mini.window.destroy();
        ui.window.destroy();
        pump(&context, 300);

        // 5. the exclusive mode, chosen in the settings: the bar shows only the dot of the Sinal, lit
        let (audio, _) = sink();
        let player = Player::new(audio).unwrap();
        let device = Device(
            Capabilities {
                samples: vec![Sample::S16],
                rates: vec![44100, 48000],
                channels: vec![2],
                dsd: vec![],
            },
            Arc::default(),
        );
        let made = device.clone();
        player.set_output_factory(move |_| Box::new(made.clone()));
        player.configure_exclusive(
            Settings {
                device: Some("hw:Audio".into()),
                dop: false,
            },
            None,
        );
        let mut track = Track::from_path(&song);
        koema_onda::probe::fill(&mut track, w);
        let cover = w.join("capa-0.png");
        track.cover = Some(cover);
        track.title = SONGS[0].0.into();
        track.artist = SONGS[0].1.into();
        track.album = SONGS[0].2.into();
        track.duration = Some(245_000_000_000);
        player.append(vec![track]);
        let ui = window(&app, &player, &look, (1280, 800));
        choose_exclusive(&ui);
        player.confirm_exclusive();
        player.play();
        wait(&context, 20, "the Sinal shows", || {
            pump(&context, 50);
            player.signal() != koema_onda::signal::Signal::Off
        });
        ui.bar.show_mode(&player);
        ui.bar.show_position(Some(83_000_000_000), Some(245_000_000_000));
        pump(&context, 500);
        assert!(ui.bar.signal.is_mapped(), "the Sinal dot is on the bar");
        assert_centred(&ui.bar, "exclusive mode");
        shoot(
            &ui.window,
            &context,
            &next("modo-exclusivo-com-o-ponto", look_name),
        );
        // the settings, "Som", with the choice of the mode
        ui.show(Page::Settings);
        pump(&context, 800);
        shoot(
            &ui.window,
            &context,
            &next("configuracoes-som-com-o-modo", look_name),
        );
        player.stop();
        ui.window.destroy();
        pump(&context, 300);

        // 6. the bar with a video: over the picture, the same bar; and the small window with the video
        let (audio, _sound) = sink();
        let player = Player::new(audio).unwrap();
        let ui = Ui::new(&app, &player, &look);
        ui.window.set_default_size(1280, 800);
        ui.window.present();
        pump(&context, 500);
        ui.open_paths(&[clip.clone()], true);
        wait_opened(&ui);
        wait(&context, 40, "the video is on its page with a frame", || {
            pump(&context, 50);
            ui.current_page() == Page::Video
                && ui.video.picture_size().is_some()
                && player.position().is_some_and(|p| p > 4_000_000_000)
        });
        ui.video.bar.freeze();
        ui.video.activity_at(std::time::Instant::now());
        pump(&context, 600);
        shoot(&ui.window, &context, &next("barra-com-video", look_name));
        assert_centred(&ui.video.bar, "over the video");
        // the same over the video in a narrow window
        common::narrow_to(&ui.window, &context, 600);
        ui.video.activity_at(std::time::Instant::now());
        pump(&context, 700);
        assert_centred(&ui.video.bar, "over the video, narrow window");
        shoot(
            &ui.window,
            &context,
            &next("barra-com-video-em-janela-estreita", look_name),
        );
        ui.window.set_default_size(1280, 800);
        pump(&context, 800);
        ui.video.activity_at(std::time::Instant::now());
        ui.video.bar.mini.emit_clicked();
        pump(&context, 800);
        pointer_on(&ui);
        pump(&context, 600);
        shoot(
            &ui.mini.window,
            &context,
            &next("janela-pequena-com-video", look_name),
        );
        ui.leave_mini();
        ui.mini.window.destroy();
        ui.window.destroy();
        pump(&context, 300);

        // 7. the bar in English and in Spanish
        for (lang, name) in [("en", "ingles"), ("es", "espanhol")] {
            set_language(locales.path(), lang);
            let player = player_with_songs(6);
            with_covers(&player, w);
            let ui = window(&app, &player, &look, (1280, 800));
            pump(&context, 500);
            shoot(
                &ui.window,
                &context,
                &next(&format!("barra-em-{name}"), look_name),
            );
            ui.window.destroy();
            pump(&context, 300);
        }
    }
}
