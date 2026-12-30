//! The exclusive mode, drawn to PNG files through GTK on a private display of GTK's own, with a device
//! of the test's own that keeps what it is given. No window opens on any real screen, no sound plays.
//!
//! Where the pictures go: the folder named by `ONDA_PICTURES_DIR`, else one inside the test's private
//! folder, which is removed at the end.

mod common;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use common::{server::*, *};
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    config::Settings,
    look::Look,
    player::{Button, Player, State},
    track::Track,
    ui::{Bar, Kind, Ui},
};
use onda_exclusivo::{Capabilities, DeviceError, DeviceFormat, DsdLayout, Output, Sample, Sink, Written};

// ---- the device ----

#[derive(Clone)]
struct Device {
    caps: Capabilities,
    got: Arc<Mutex<Vec<u8>>>,
}

struct Writes(Device);

impl Device {
    fn new(samples: &[Sample], rates: &[u32], dsd: &[DsdLayout]) -> Device {
        Device {
            caps: Capabilities {
                samples: samples.to_vec(),
                rates: rates.to_vec(),
                channels: vec![2],
                dsd: dsd.to_vec(),
            },
            got: Arc::default(),
        }
    }
}

impl Output for Device {
    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        Ok(self.caps.clone())
    }
    fn open(&mut self, _: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        Ok(Box::new(Writes(self.clone())))
    }
}

impl Sink for Writes {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        std::thread::sleep(Duration::from_millis(20));
        self.0.got.lock().unwrap().extend_from_slice(frames);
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

// ---- files ----

/// A 24-bit stereo WAV at `rate`, a slow ramp so that it is not silence.
fn write_wav24(path: &Path, rate: u32, frames: u32) {
    let data_len = frames * 6;
    let mut b = Vec::new();
    b.extend(b"RIFF");
    b.extend((36 + data_len).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(rate.to_le_bytes());
    b.extend((rate * 6).to_le_bytes());
    b.extend(6u16.to_le_bytes());
    b.extend(24u16.to_le_bytes());
    b.extend(b"data");
    b.extend(data_len.to_le_bytes());
    for at in 0..frames {
        let v = (((at % 400) as i32 - 200) * 9000).to_le_bytes();
        b.extend(&v[..3]);
        b.extend(&v[..3]);
    }
    std::fs::write(path, b).unwrap();
}

/// A DSF file of two channels of `bytes` bytes each at `rate` bits per second.
fn write_dsf(path: &Path, bytes: usize, rate: u32) {
    const BLOCK: usize = 4096;
    let blocks = bytes.div_ceil(BLOCK);
    let mut data = Vec::new();
    for b in 0..blocks {
        for c in 0..2u8 {
            data.extend((0..BLOCK).map(|i| (i as u8).wrapping_mul(31).wrapping_add(c * 7 + b as u8) | 0x81));
        }
    }
    let total = 28 + 52 + 12 + data.len();
    let mut f = Vec::new();
    f.extend(b"DSD ");
    f.extend(28u64.to_le_bytes());
    f.extend((total as u64).to_le_bytes());
    f.extend(0u64.to_le_bytes());
    f.extend(b"fmt ");
    f.extend(52u64.to_le_bytes());
    f.extend(1u32.to_le_bytes());
    f.extend(0u32.to_le_bytes());
    f.extend(2u32.to_le_bytes());
    f.extend(2u32.to_le_bytes());
    f.extend(rate.to_le_bytes());
    f.extend(1u32.to_le_bytes());
    f.extend((blocks as u64 * BLOCK as u64 * 8).to_le_bytes());
    f.extend((BLOCK as u32).to_le_bytes());
    f.extend(0u32.to_le_bytes());
    f.extend(b"data");
    f.extend((12 + data.len() as u64).to_le_bytes());
    f.extend(data);
    std::fs::write(path, f).unwrap();
}

/// A cover drawn by the test: a gradient, a sun and waves.
fn draw_cover(path: &Path, seed: usize) {
    let mut surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 400, 400).unwrap();
    let cr = gtk::cairo::Context::new(&surface).unwrap();
    let palettes = [
        ((0.03, 0.12, 0.25), (0.1, 0.35, 0.65), (0.92, 0.72, 0.5)),
        ((0.45, 0.3, 0.2), (0.85, 0.6, 0.35), (0.98, 0.9, 0.7)),
        ((0.15, 0.35, 0.3), (0.3, 0.6, 0.5), (0.95, 0.85, 0.55)),
    ];
    let (a, b, sun) = palettes[seed % 3];
    let gradient = gtk::cairo::LinearGradient::new(0.0, 0.0, 400.0, 400.0);
    gradient.add_color_stop_rgb(0.0, a.0, a.1, a.2);
    gradient.add_color_stop_rgb(1.0, b.0, b.1, b.2);
    cr.set_source(&gradient).unwrap();
    cr.paint().unwrap();
    cr.set_source_rgb(sun.0, sun.1, sun.2);
    cr.arc(200.0, 160.0, 70.0, 0.0, std::f64::consts::TAU);
    cr.fill().unwrap();
    for wave in 0..3 {
        cr.set_source_rgba(a.0, a.1, a.2, 0.55);
        let base = 250.0 + wave as f64 * 40.0;
        cr.move_to(0.0, base);
        for x in (0..=400).step_by(20) {
            cr.line_to(x as f64, base + (x as f64 / 30.0 + wave as f64).sin() * 12.0);
        }
        cr.line_to(400.0, 400.0);
        cr.line_to(0.0, 400.0);
        cr.fill().unwrap();
    }
    drop(cr);
    surface.flush();
    let stride = surface.stride() as usize;
    let bytes = glib::Bytes::from_owned(surface.data().unwrap().to_vec());
    gtk::gdk::MemoryTexture::new(
        400,
        400,
        gtk::gdk::MemoryFormat::B8g8r8a8Premultiplied,
        &bytes,
        stride,
    )
    .save_to_png(path)
    .unwrap();
}

// ---- drawing ----

fn pictures_dir() -> PathBuf {
    match std::env::var_os("ONDA_PICTURES_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => barrier_root().join("pictures"),
    }
}

/// Draws `widget` as it is now to `path`.
fn shoot(widget: &impl IsA<gtk::Widget>, context: &glib::MainContext, path: &Path) {
    let widget = widget.as_ref();
    pump(context, 700);
    wait(context, 10, "the widget has a size", || {
        widget.width() > 0 && widget.height() > 0
    });
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let mut node = None;
    for _ in 0..10 {
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(
            snapshot.upcast_ref::<gtk::gdk::Snapshot>(),
            widget.width() as f64,
            widget.height() as f64,
        );
        node = snapshot.to_node();
        if node.is_some() {
            break;
        }
        pump(context, 300);
    }
    let renderer = gtk::gsk::CairoRenderer::new();
    renderer.realize(None::<&gtk::gdk::Surface>).unwrap();
    let texture = renderer.render_texture(&node.expect("the widget drew something"), None);
    texture.save_to_png(path).unwrap();
    renderer.unrealize();
    eprintln!("picture: {}", path.file_name().unwrap().to_string_lossy());
}

fn texts_in(widget: &gtk::Widget, into: &mut Vec<String>) {
    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
        into.push(label.text().to_string());
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        texts_in(&c, into);
        child = c.next_sibling();
    }
}

const SONGS: &[(&str, &str, &str)] = &[
    ("Farol de Papel", "Marina Calado", "Maré Mansa"),
    ("Janela para o Mar", "Marina Calado", "Maré Mansa"),
    (
        "Ciranda do Fim da Tarde",
        "Tião do Cavaquinho",
        "Rua das Jabuticabeiras",
    ),
    ("Águas de Março", "Elis Regina", ""),
    ("Pedra e Brisa", "Orquestra Vale Verde", "Pedra e Brisa"),
];

/// A track with the invented title of song number `n` and a cover, over the real file at `path`.
fn track(dir: &Path, path: &Path, n: usize, format: &str) -> Track {
    let cover = dir.join(format!("cover-{n}.png"));
    draw_cover(&cover, n);
    let mut track = Track::from_path(path);
    let (title, artist, album) = SONGS[n % SONGS.len()];
    track.title = title.into();
    track.artist = artist.into();
    track.album = album.into();
    track.duration = Some(245_000_000_000);
    track.cover = Some(cover);
    track.format = format.into();
    track.read = true;
    track
}

/// A player with the device named and the factory that builds the test's own, one file queued per
/// path, the mode on and confirmed, playing until the Sinal shows (when `play`).
fn exclusive_player(
    dir: &Path,
    context: &glib::MainContext,
    device: &Device,
    dop: bool,
    files: &[(&Path, &str)],
    play: bool,
) -> Player {
    let (sink, _) = sink();
    let player = Player::new(sink).unwrap();
    let made = device.clone();
    player.set_output_factory(move |_| Box::new(made.clone()));
    player.configure_exclusive(
        Settings {
            device: Some("hw:Audio".into()),
            dop,
        },
        None,
    );
    player.append(
        files
            .iter()
            .enumerate()
            .map(|(n, (path, format))| track(dir, path, n, format))
            .collect(),
    );
    if play {
        player.set_exclusive(true);
        player.confirm_exclusive();
        player.play();
        wait(context, 20, "the Sinal shows", || {
            player.signal() != koema_onda::signal::Signal::Off
        });
    }
    player
}

/// The bar of `player` as the window would show it, in a column of its own.
fn bar_of(player: &Player) -> Bar {
    let bar = Bar::new(player, Kind::Window);
    bar.freeze();
    bar.show_track(player.current_track().as_ref(), true, true);
    bar.show_state(if player.state() == State::Playing {
        State::Playing
    } else {
        State::Paused
    });
    bar.show_position(Some(83_000_000_000), Some(245_000_000_000));
    bar.show_mode(player);
    bar
}

/// A window with `rows` (a caption and a bar each) one under the other, in the look, drawn to `path`.
fn stack(
    app: &gtk::Application,
    context: &glib::MainContext,
    look: &Look,
    rows: &[(&str, &Bar)],
    path: &Path,
) {
    let (sink, _) = sink();
    let player = Player::new(sink).unwrap();
    let ui = Ui::new(app, &player, look);
    ui.bar.freeze();
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    column.set_margin_top(12);
    column.set_margin_bottom(12);
    column.set_margin_start(12);
    column.set_margin_end(12);
    for (caption, bar) in rows {
        let label = gtk::Label::new(Some(caption));
        label.set_xalign(0.0);
        label.add_css_class("page-about");
        column.append(&label);
        column.append(&bar.root);
    }
    ui.window.set_child(Some(&column));
    ui.window.set_default_size(1280, 100 + 110 * rows.len() as i32);
    ui.window.present();
    pump(context, 500);
    shoot(&ui.window, context, path);
    // the bars go back to nowhere before the window goes
    for (_, bar) in rows {
        column.remove(&bar.root);
    }
    ui.window.destroy();
    pump(context, 200);
}

/// Compiles the catalogues as the package does, into `into`.
fn compile_catalogues(into: &Path) {
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    for lang in ["en", "es"] {
        let dir = into.join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        let status = std::process::Command::new("msgfmt")
            .args(["-o"])
            .arg(dir.join("koema-onda.mo"))
            .arg(po.join(format!("{lang}.po")))
            .status()
            .expect("msgfmt is installed");
        assert!(status.success());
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

#[test]
fn the_exclusive_mode_is_drawn_in_its_states() {
    setup();
    let broadway = Broadway::start(65);
    broadway.use_in_this_process();
    // SAFETY: the one test of this binary, before GTK starts.
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    gtk::init().expect("GTK starts on the private display");
    assert_eq!(
        gtk::gdk::Display::default().unwrap().type_().name(),
        "GdkBroadwayDisplay"
    );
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

    // the files: 24 bits at 96 kHz, a lossy one, DSD, and music at 44.1 kHz
    let hires = w.join("alta.wav");
    write_wav24(&hires, 96000, 96000 * 6);
    let plain = w.join("comum.wav");
    write_wav(
        &plain,
        44100,
        &(0..44100 * 6)
            .map(|a: u32| (a % 200) as i16 * 30 - 3000)
            .collect::<Vec<i16>>(),
    );
    let lossy = w.join("com-perdas.ogg");
    make_tone(&lossy, FORMATS[3], 6.0, 330, "");
    let dsd = w.join("um-bit.dsf");
    write_dsf(&dsd, 400_000, 2_822_400);
    let device_24 = Device::new(&[Sample::S24In32], &[44100, 48000, 96000], &[]);
    let device_16 = Device::new(&[Sample::S16], &[44100, 48000], &[]);
    let device_dsd = Device::new(&[Sample::S24In32], &[44100, 88200, 176400], &[DsdLayout::U32Be]);

    // ---- 01: the three states of the button, with the Sinal (dark and light, English and Spanish) ----
    let states = |look: &Look, name: &str| {
        let off = exclusive_player(w, &context, &device_24, false, &[(&hires, "FLAC")], false);
        off.set_exclusive(false);
        let asked = exclusive_player(w, &context, &device_24, false, &[(&hires, "FLAC")], false);
        asked.set_exclusive(true);
        let on = exclusive_player(w, &context, &device_24, false, &[(&hires, "FLAC")], true);
        assert_eq!(on.exclusive_button(), Button::On);
        assert_eq!(asked.exclusive_button(), Button::Asked);
        let (a, b, c) = (bar_of(&off), bar_of(&asked), bar_of(&on));
        stack(
            &app,
            &context,
            look,
            &[
                (&gettext_caption("Desligado"), &a),
                (&gettext_caption("Pedido"), &b),
                (&gettext_caption("Ligado"), &c),
            ],
            &out.join(name),
        );
        assert_eq!(on.signal().name(), koema_onda::i18n::gettext("Bit a bit"));
        on.stop();
    };
    states(
        &Look::new(true),
        "modo-exclusivo-01-botao-tres-estados-escuro.png",
    );
    states(
        &Look::new(false),
        "modo-exclusivo-01-botao-tres-estados-claro.png",
    );

    // ---- 02: "Direto", and DSD natively and as DoP ----
    {
        let direct = exclusive_player(w, &context, &device_16, false, &[(&lossy, "Ogg")], true);
        let native = exclusive_player(w, &context, &device_dsd, false, &[(&dsd, "DSF")], true);
        // a device that takes DoP and not DSD itself
        let dop_only = Device::new(&[Sample::S24In32], &[44100, 176400], &[]);
        let dop = exclusive_player(w, &context, &dop_only, true, &[(&dsd, "DSF")], true);
        let (a, b, c) = (bar_of(&direct), bar_of(&native), bar_of(&dop));
        assert_eq!(direct.signal().name(), "Direto");
        assert_eq!(native.signal().chip().as_deref(), Some("DSD nativo"));
        assert_eq!(dop.signal().chip().as_deref(), Some("DoP"));
        stack(
            &app,
            &context,
            &Look::new(true),
            &[
                ("Arquivo com perdas: Direto", &a),
                ("DSD em um aparelho que recebe DSD", &b),
                ("DSD em um aparelho que recebe DoP", &c),
            ],
            &out.join("modo-exclusivo-02-direto-e-dsd-escuro.png"),
        );
        for p in [direct, native, dop] {
            p.stop();
        }
    }

    // ---- 03: the volume warning, and 04: the bar with no volume and no position, with the reasons ----
    for (dark, name) in [(true, "escuro"), (false, "claro")] {
        let look = Look::new(dark);
        let songs = [&plain, &hires, &plain];
        let player = exclusive_player(
            w,
            &context,
            &device_24,
            false,
            &[(songs[0], "WAV"), (songs[1], "FLAC")],
            false,
        );
        let ui = Ui::new(&app, &player, &look);
        ui.bar.freeze();
        ui.window.set_default_size(1280, 800);
        ui.window.present();
        pump(&context, 500);
        choose_exclusive(&ui);
        player.play();
        pump(&context, 500);
        let warning = ui.warning().expect("the warning is on the screen");
        pump(&context, 500);
        shoot(
            &warning.window,
            &context,
            &out.join(format!("modo-exclusivo-03-aviso-do-volume-{name}.png")),
        );
        warning.go.emit_clicked();
        wait(&context, 20, "the Sinal shows", || {
            player.signal().name() == "Bit a bit"
        });
        ui.bar.show_position(Some(83_000_000_000), Some(245_000_000_000));
        // the reasons are tooltips, which are not part of a window's picture: they are written under the
        // window, as the test reads them from the controls
        let notes = gtk::Box::new(gtk::Orientation::Vertical, 4);
        notes.set_margin_top(8);
        notes.set_margin_bottom(8);
        notes.set_margin_start(16);
        notes.set_margin_end(16);
        for (what, control) in [("Dica do volume", ui.bar.volume.clone().upcast::<gtk::Widget>())] {
            let text = control.tooltip_text().expect("the reason is the tooltip");
            let label = gtk::Label::new(Some(&format!("{what} (ao passar o ponteiro): {text}")));
            label.set_xalign(0.0);
            label.set_wrap(true);
            label.add_css_class("page-about");
            notes.append(&label);
        }
        let content = ui.window.child().expect("the window has its content");
        let both = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.set_vexpand(true);
        ui.window.set_child(None::<&gtk::Widget>);
        both.append(&content);
        both.append(&notes);
        ui.window.set_child(Some(&both));
        assert!(!ui.bar.volume.is_sensitive() && ui.bar.position.is_sensitive());
        shoot(
            &ui.window,
            &context,
            &out.join(format!("modo-exclusivo-04-sem-volume-{name}.png")),
        );
        player.stop();
        ui.window.destroy();
        pump(&context, 200);
    }

    // ---- 05: a track the device does not take, marked in the Fila with the reason ----
    for (dark, name) in [(true, "escuro"), (false, "claro")] {
        let look = Look::new(dark);
        let (sink, _) = sink();
        let player = Player::new(sink).unwrap();
        let made = device_16.clone();
        player.set_output_factory(move |_| Box::new(made.clone()));
        player.configure_exclusive(
            Settings {
                device: Some("hw:Audio".into()),
                dop: false,
            },
            None,
        );
        let list: Vec<(&Path, &str)> = vec![
            (&plain, "WAV"),
            (&hires, "FLAC"),
            (&plain, "WAV"),
            (&plain, "WAV"),
        ];
        player.append(
            list.iter()
                .enumerate()
                .map(|(n, (p, f))| track(w, p, n, f))
                .collect(),
        );
        let ui = Ui::new(&app, &player, &look);
        ui.bar.freeze();
        ui.window.set_default_size(1280, 800);
        ui.window.present();
        pump(&context, 500);
        choose_exclusive(&ui);
        player.play_index(1);
        pump(&context, 400);
        ui.warning().expect("the warning").go.emit_clicked();
        // the track is refused when its turn comes (nothing was known beforehand): the question, and
        // "Pular estas" goes on to the next
        wait(&context, 20, "the question", || ui.asking().is_some());
        ui.asking().unwrap().skip.emit_clicked();
        wait(&context, 20, "the track is refused", || {
            player.tracks()[1].refusal.is_some()
        });
        wait(&context, 20, "the next plays", || {
            player.current() == Some(2) && player.signal() != koema_onda::signal::Signal::Off
        });
        ui.bar.show_position(Some(12_000_000_000), Some(245_000_000_000));
        let mut texts = Vec::new();
        texts_in(ui.fila.root.upcast_ref(), &mut texts);
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("Não toca no modo exclusivo: o arquivo")),
            "{texts:?}"
        );
        shoot(
            &ui.window,
            &context,
            &out.join(format!("modo-exclusivo-05-faixa-recusada-na-fila-{name}.png")),
        );
        player.stop();
        ui.window.destroy();
        pump(&context, 200);
    }

    // ---- 06: the device busy: the sound server's holder says no ----
    {
        let bus = Bus::start("pictures");
        let server = Fake::start(&bus, 4040, Answer::No);
        let onda = bus.connect();
        let (sink, _) = sink();
        let player = Player::new(sink).unwrap();
        let made = device_24.clone();
        player.set_output_factory(move |_| Box::new(made.clone()));
        player.configure_exclusive(
            Settings {
                device: Some("hw:4040".into()),
                dop: false,
            },
            Some(onda),
        );
        player.append((0..4).map(|n| track(w, &plain, n, "FLAC")).collect());
        let ui = Ui::new(&app, &player, &Look::new(true));
        ui.bar.freeze();
        ui.window.set_default_size(1280, 800);
        ui.window.present();
        pump(&context, 500);
        choose_exclusive(&ui);
        player.play();
        pump(&context, 400);
        ui.warning().expect("the warning").go.emit_clicked();
        wait(&context, 20, "the device is busy", || {
            !ui.fila.notice_text().is_empty()
        });
        assert_eq!(player.exclusive_button(), Button::Asked, "the button stays on");
        assert_eq!(*server.asked.borrow(), vec![10]);
        assert!(ui.fila.notice_text().contains("em uso por outro programa"));
        shoot(
            &ui.window,
            &context,
            &out.join("modo-exclusivo-06-aparelho-ocupado-escuro.png"),
        );
        ui.window.destroy();
        pump(&context, 200);
    }

    // ---- 07 and 08: English and Spanish, once each: the three states and the warning ----
    let locale = tempfile::tempdir().unwrap();
    compile_catalogues(locale.path());
    for (lang, name) in [("en", "ingles"), ("es", "espanhol")] {
        set_language(locale.path(), lang);
        let off = exclusive_player(w, &context, &device_24, false, &[(&hires, "FLAC")], false);
        let asked = exclusive_player(w, &context, &device_24, false, &[(&hires, "FLAC")], false);
        asked.set_exclusive(true);
        let on = exclusive_player(w, &context, &device_24, false, &[(&hires, "FLAC")], true);
        let (a, b, c) = (bar_of(&off), bar_of(&asked), bar_of(&on));
        let words: Vec<String> = ["Desligado", "Pedido", "Ligado"]
            .iter()
            .map(|w| gettext_caption(w))
            .collect();
        stack(
            &app,
            &context,
            &Look::new(true),
            &[(&words[0], &a), (&words[1], &b), (&words[2], &c)],
            &out.join(format!("modo-exclusivo-07-botao-tres-estados-{name}.png")),
        );
        on.stop();
        let player = exclusive_player(w, &context, &device_24, false, &[(&plain, "WAV")], false);
        let ui = Ui::new(&app, &player, &Look::new(true));
        ui.bar.freeze();
        ui.window.set_default_size(1280, 800);
        ui.window.present();
        pump(&context, 500);
        choose_exclusive(&ui);
        player.play();
        pump(&context, 500);
        let warning = ui.warning().expect("the warning");
        shoot(
            &warning.window,
            &context,
            &out.join(format!("modo-exclusivo-08-aviso-do-volume-{name}.png")),
        );
        warning.cancel.emit_clicked();
        ui.window.destroy();
        pump(&context, 200);
    }
}

/// The words under the bars in the pictures: the state each bar is in, in the language of the run.
fn gettext_caption(state: &str) -> String {
    // the captions are the test's own words for the picture, not the program's: in English and Spanish
    // they follow the language the run was set to
    let lang = std::env::var("LANGUAGE").unwrap_or_default();
    let pick = |pt: &str, en: &str, es: &str| match lang.as_str() {
        "en" => en.to_owned(),
        "es" => es.to_owned(),
        _ => pt.to_owned(),
    };
    match state {
        "Desligado" => pick(
            "Desligado: o botão com a palavra; o Sinal apagado",
            "Off: the button with its word; the Sinal off",
            "Apagado: el botón con la palabra; la señal apagada",
        ),
        "Pedido" => pick(
            "Pedido: o aparelho foi pedido e ainda não é do Onda; o Sinal segue apagado",
            "Asked: the device was asked for and is not Onda's yet; the Sinal stays off",
            "Pedido: el dispositivo se pidió y aún no es de Onda; la señal sigue apagada",
        ),
        _ => pick(
            "Ligado: o aparelho é do Onda; o Sinal diz o que sai",
            "On: the device is Onda's; the Sinal says what goes out",
            "Activado: el dispositivo es de Onda; la señal dice lo que sale",
        ),
    }
}
