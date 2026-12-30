//! The control bar, the same on every page and over the video: the thumbnail and the track on the left,
//! the transport in the middle (repeat, ten seconds back, previous, play and pause, next, ten seconds
//! forward, shuffle), and on the right the Sinal as a dot (only in the exclusive mode), the volume, full
//! screen and the small window. The progress is on top, the whole width. The transport is always at the
//! exact centre of the bar; when the sides do not fit, they give way: the title ellipsizes, then the words
//! of the track go, then the volume slider becomes its button only.

use std::{cell::Cell, rc::Rc, time::Duration};

use gtk::prelude::*;
use gtk4 as gtk;

use super::transport::Transport;
use crate::{
    i18n::{clock, fill, gettext},
    player::{Button, Player, State},
    signal::Look,
    track::Track,
};

/// The icon of Onda: one place, so that the final one is set here.
/// What stands where a cover would be, when there is none.
pub const NO_COVER: &str = "audio-x-generic-symbolic";

pub const APP_ICON: &str = "org.koema.Onda";

/// The button of the small window: Onda's own symbolic icon, a small window inside a big one.
pub const MINI_ICON: &str = "org.koema.Onda.MiniPlayer-symbolic";

/// Where the bar is: at the foot of the window, or over a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Window,
    Video,
}

#[derive(Clone)]
pub struct Bar {
    pub root: gtk::Box,
    pub kind: Kind,
    /// The thumbnail: the cover (or the music placeholder), or a frame of the video.
    pub cover: gtk::Image,
    thumb: gtk::Stack,
    frame: gtk::Image,
    pub title: gtk::Label,
    pub artist: gtk::Label,
    pub open_now: gtk::Button,
    pub transport: Transport,
    pub play: gtk::Button,
    pub previous: gtk::Button,
    pub next: gtk::Button,
    pub repeat: gtk::Button,
    pub shuffle: gtk::Button,
    pub back: gtk::Button,
    pub forward: gtk::Button,
    pub position: gtk::Scale,
    /// The progress drawn as a wave, under the slider.
    wave: super::wave::Wave,
    pub elapsed: gtk::Label,
    pub total: gtk::Label,
    pub volume: gtk::Scale,
    pub fullscreen: gtk::Button,
    /// The small floating window (or, in it, the way back).
    pub mini: gtk::Button,
    /// The Sinal as a small dot, where the mode list used to be: shown only while the exclusive mode is
    /// on, it says the mode and the format, and a click on it opens the settings.
    pub signal: gtk::Button,
    signal_dot: gtk::Box,
    texts: gtk::Box,
    side_left: gtk::Box,
    side_right: gtk::Box,
    centre: gtk::CenterBox,
    volume_box: gtk::Box,
    /// Stands for the slider when the bar is too narrow for it.
    pub volume_button: gtk::MenuButton,
    volume_holder: gtk::Box,
    width_seen: Rc<Cell<i32>>,
    /// Whether the volume slider stands in its small popover (the bar has no room for it).
    compact: Rc<Cell<bool>>,
    updating: Rc<Cell<bool>>,
    /// Set while the program moves the volume slider itself: the slider's own handler does nothing then.
    syncing: Rc<Cell<bool>>,
    frozen: Rc<Cell<bool>>,
    /// The track the position slider is measured for.
    measured: Rc<Cell<Option<u64>>>,
    /// What the player was last said to be doing.
    state: Rc<Cell<State>>,
}

fn icon_button(icon: &str, name: &str, classes: &[&str]) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    for class in classes {
        button.add_css_class(class);
    }
    button.set_tooltip_text(Some(name));
    button.update_property(&[gtk::accessible::Property::Label(name)]);
    button
}

impl Bar {
    pub fn new(player: &Player, kind: Kind) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.add_css_class("barra");
        if kind == Kind::Video {
            root.add_css_class("barra-video");
        }

        // the progress, on top, the whole width
        let progress = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let elapsed = gtk::Label::new(Some("0:00"));
        let total = gtk::Label::new(Some("0:00"));
        for label in [&elapsed, &total] {
            label.add_css_class("tempo");
            label.set_width_chars(5);
        }
        elapsed.set_xalign(0.0);
        total.set_xalign(1.0);
        let position = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 1.0);
        position.set_hexpand(true);
        position.set_draw_value(false);
        position.update_property(&[gtk::accessible::Property::Label(&match kind {
            Kind::Window => gettext("Posição na faixa"),
            Kind::Video => gettext("Posição no vídeo"),
        })]);
        position.add_css_class("onda-posicao");
        position.set_valign(gtk::Align::Center);
        let wave = super::wave::Wave::new(&position.adjustment());
        let dimmed = wave.area.clone();
        position.connect_sensitive_notify(move |slider| {
            dimmed.set_opacity(if slider.is_sensitive() { 1.0 } else { 0.4 })
        });
        let line = gtk::Overlay::new();
        line.set_hexpand(true);
        line.set_child(Some(&wave.area));
        line.add_overlay(&position);
        progress.append(&elapsed);
        progress.append(&line);
        progress.append(&total);
        root.append(&progress);

        // the track: the thumbnail and the words
        let left = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let cover = gtk::Image::new();
        cover.set_pixel_size(52);
        cover.set_overflow(gtk::Overflow::Hidden);
        cover.add_css_class("capa-pequena");
        cover.set_valign(gtk::Align::Center);
        // a frame of the video where a cover would be: an image of the same size, so that the picture's
        // own size (a whole frame) never sets the size of the bar
        let frame = gtk::Image::new();
        frame.set_pixel_size(52);
        frame.set_overflow(gtk::Overflow::Hidden);
        frame.add_css_class("capa-pequena");
        frame.add_css_class("capa-quadro");
        frame.set_valign(gtk::Align::Center);
        let thumb = gtk::Stack::new();
        thumb.add_named(&cover, Some("capa"));
        thumb.add_named(&frame, Some("quadro"));
        thumb.set_valign(gtk::Align::Center);
        let texts = gtk::Box::new(gtk::Orientation::Vertical, 0);
        texts.set_valign(gtk::Align::Center);
        let label = || {
            gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(14)
                .width_chars(14)
                .build()
        };
        let (title, artist) = (label(), label());
        title.add_css_class("barra-titulo");
        artist.add_css_class("barra-artista");
        texts.append(&title);
        texts.append(&artist);
        let open_now = gtk::Button::new();
        open_now.set_child(Some(&{
            let inner = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            inner.append(&thumb);
            inner.append(&texts);
            inner
        }));
        open_now.add_css_class("flat");
        open_now.set_tooltip_text(Some(&gettext("Reproduzindo agora")));
        open_now.update_property(&[gtk::accessible::Property::Label(&gettext(
            "Abrir Reproduzindo agora",
        ))]);
        if kind == Kind::Video {
            // over the video the track is only shown: it leads nowhere
            open_now.set_focusable(false);
            open_now.set_can_target(false);
        }
        left.append(&open_now);

        let transport = Transport::new(player);

        // the Sinal, as a small dot: lit only when the sound reaches the device bit for bit
        let signal_dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        signal_dot.add_css_class("sinal-ponto");
        signal_dot.add_css_class("ponto-apagado");
        signal_dot.set_halign(gtk::Align::Center);
        signal_dot.set_valign(gtk::Align::Center);
        let signal = gtk::Button::new();
        signal.set_child(Some(&signal_dot));
        signal.add_css_class("flat");
        signal.add_css_class("sinal-botao");
        signal.set_valign(gtk::Align::Center);
        signal.set_visible(false);

        // the volume
        let volume_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let volume = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.02);
        // a scale's wheel moves by the page increment (ten steps by default: half the range per notch)
        volume.set_increments(0.02, 0.02);
        super::fine_scroll::follow(&volume);
        volume.set_draw_value(false);
        volume.set_size_request(72, -1);
        volume.set_value(player.volume());
        let volume_name = gettext("Volume do Onda");
        volume.set_tooltip_text(Some(&volume_name));
        volume.update_property(&[gtk::accessible::Property::Label(&volume_name)]);
        volume_box.append(&gtk::Image::from_icon_name("audio-volume-high-symbolic"));
        volume_box.append(&volume);
        // when there is no room for the slider, a button of the volume opens it in a small popover
        let volume_holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        volume_holder.set_margin_start(6);
        volume_holder.set_margin_end(6);
        let volume_popover = gtk::Popover::new();
        volume_popover.set_child(Some(&volume_holder));
        let volume_button = gtk::MenuButton::new();
        volume_button.set_icon_name("audio-volume-high-symbolic");
        volume_button.add_css_class("ctl");
        volume_button.set_popover(Some(&volume_popover));
        volume_button.set_visible(false);
        let fullscreen = icon_button("view-fullscreen-symbolic", &gettext("Tela cheia"), &["ctl"]);
        let mini = icon_button(MINI_ICON, &gettext("Janela pequena"), &["ctl"]);

        let right = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        right.set_valign(gtk::Align::Center);
        right.set_halign(gtk::Align::End);
        right.append(&signal);
        right.append(&volume_box);
        right.append(&volume_button);
        right.append(&fullscreen);
        right.append(&mini);

        // the transport is the centre of the bar; the track and the rest give way at its sides
        left.set_halign(gtk::Align::Start);
        let centre = gtk::CenterBox::new();
        centre.set_start_widget(Some(&left));
        centre.set_center_widget(Some(&transport.root));
        centre.set_end_widget(Some(&right));
        root.append(&centre);

        let bar = Self {
            root,
            kind,
            cover,
            thumb,
            frame,
            title,
            artist,
            open_now,
            play: transport.play.clone(),
            previous: transport.previous.clone(),
            next: transport.next.clone(),
            repeat: transport.repeat.clone(),
            shuffle: transport.shuffle.clone(),
            back: transport.back.clone(),
            forward: transport.forward.clone(),
            transport,
            position,
            wave,
            elapsed,
            total,
            volume,
            fullscreen,
            mini,
            signal,
            signal_dot,
            texts,
            side_left: left,
            side_right: right,
            centre,
            volume_box,
            volume_button,
            volume_holder,
            width_seen: Rc::default(),
            compact: Rc::default(),
            updating: Rc::default(),
            syncing: Rc::default(),
            frozen: Rc::default(),
            measured: Rc::default(),
            state: Rc::new(Cell::new(player.state())),
        };
        bar.keep_the_sides_in_their_room();
        bar.wire(player);
        bar.show_mode(player);
        bar.show_playback(player);
        bar
    }

    /// The sides of the bar give way to the transport, in this order: the words of the track shrink (the
    /// title ellipsizes), then they go, then the volume slider becomes its button only. Decided by the
    /// bar's real width, so the transport never leaves the centre.
    fn keep_the_sides_in_their_room(&self) {
        let this = self.clone();
        super::watch_size(&self.root, move |_| {
            let width = this.centre.width();
            if width != this.width_seen.replace(width) {
                this.fit();
            }
        });
    }

    /// Takes the first stage at which both sides fit in the room the transport leaves them.
    pub fn fit(&self) {
        let width = self.centre.width();
        if width <= 0 {
            return;
        }
        let natural = |widget: &gtk::Widget| widget.measure(gtk::Orientation::Horizontal, -1).1;
        let middle = natural(self.transport.root.upcast_ref());
        // the least the bar can be, so that the sides at their smallest still leave the transport its
        // centre (the room of the Sinal dot is kept even while it is not shown)
        self.stage(3);
        let dot = if self.signal.is_visible() {
            0
        } else {
            natural(self.signal.upcast_ref()).max(28) + 2
        };
        let side = natural(self.side_left.upcast_ref()).max(natural(self.side_right.upcast_ref()) + dot);
        self.centre.set_size_request(middle + 2 * (side + 12), -1);
        let room = (width - middle) / 2 - 12;
        for stage in 0..=3 {
            self.stage(stage);
            if natural(self.side_left.upcast_ref()) <= room && natural(self.side_right.upcast_ref()) <= room {
                break;
            }
        }
    }

    fn stage(&self, stage: u8) {
        let chars = if stage == 0 { 14 } else { 6 };
        for label in [&self.title, &self.artist] {
            label.set_width_chars(chars);
            label.set_max_width_chars(chars);
        }
        self.texts.set_visible(stage < 2);
        let compact = stage >= 3;
        if compact != self.compact.replace(compact) {
            let slider = self.volume.upcast_ref::<gtk::Widget>();
            if compact {
                self.volume_box.remove(slider);
                self.volume_holder.append(slider);
            } else {
                self.volume_holder.remove(slider);
                self.volume_box.append(slider);
            }
            self.volume_box.set_visible(!compact);
            self.volume_button.set_visible(compact);
        }
    }

    fn wire(&self, player: &Player) {
        let (p, duration_of) = (player.clone(), self.position.clone());
        let updating = self.updating.clone();
        self.position.connect_change_value(move |_, _, value| {
            if !updating.get() {
                let top = duration_of.adjustment().upper();
                p.seek((value.clamp(0.0, top) * 1e9) as u64);
            }
            glib::Propagation::Proceed
        });
        let (p, syncing) = (player.clone(), self.syncing.clone());
        self.volume.connect_value_changed(move |scale| {
            if syncing.get() {
                return;
            }
            // in the exclusive mode, on a device with a control, the slider is the device's own volume
            match p.device_volume() {
                Some(level) => {
                    if (level - scale.value()).abs() > 1e-9 {
                        p.set_device_volume(scale.value());
                    }
                }
                None if (p.volume() - scale.value()).abs() > 1e-9 => p.set_volume(scale.value()),
                None => {}
            }
        });
        // the position follows the player four times a second
        let this = self.clone();
        let p = player.clone();
        glib::timeout_add_local(Duration::from_millis(250), move || {
            if this.frozen.get() || this.root.root().is_none() {
                return glib::ControlFlow::Continue;
            }
            this.show_position(
                p.position(),
                p.duration().or(p.current_track().and_then(|t| t.duration)),
            );
            glib::ControlFlow::Continue
        });
    }

    /// Where the frames of a video are drawn, for the thumbnail of a track that is a video.
    pub fn set_video_frames(&self, paintable: Option<&gtk::gdk::Paintable>) {
        self.frame.set_paintable(paintable);
    }

    pub fn show_position(&self, position: Option<u64>, duration: Option<u64>) {
        self.updating.set(true);
        let seconds = |ns: u64| ns as f64 / 1e9;
        let duration_s = duration.map(seconds).unwrap_or(0.0);
        self.position.set_range(0.0, duration_s.max(1.0));
        self.position
            .set_value(position.map(seconds).unwrap_or(0.0).min(duration_s));
        self.position
            .set_sensitive(duration.is_some() && position.is_some());
        self.elapsed.set_text(&clock(position.unwrap_or(0)));
        self.total
            .set_text(&duration.map(clock).unwrap_or_else(|| "0:00".into()));
        // what a screen reader says of the slider: the times, not a number of seconds
        self.position
            .update_property(&[gtk::accessible::Property::ValueText(&fill(
                gettext("{} de {}"),
                &[&self.elapsed.text(), &self.total.text()],
            ))]);
        self.updating.set(false);
    }

    /// The Sinal dot, and what the mode takes away (the volume of the program), as the player says they are.
    pub fn show_mode(&self, player: &Player) {
        let button = player.exclusive_button();
        // a video always plays in the shared mode: the dot is for music
        let video = self.kind == Kind::Video;
        let signal = player.signal();
        let shown = !video && button != Button::Off;
        self.signal.set_visible(shown);
        // the dot is lit only when the sound reaches the device bit for bit
        let lit = shown && signal.look() == Look::BitPerfect;
        self.signal_dot
            .remove_css_class(if lit { "ponto-apagado" } else { "ponto-bit" });
        self.signal_dot
            .add_css_class(if lit { "ponto-bit" } else { "ponto-apagado" });
        // what the pointer and the screen reader say of it: the mode and the format
        let (saying, tooltip) = match button {
            Button::Asked => (gettext("pedindo o aparelho"), gettext("Pedindo o aparelho")),
            _ => (
                gettext("exclusivo"),
                [
                    Some(gettext("Modo exclusivo")),
                    Some(signal.name()),
                    signal.format(),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · "),
            ),
        };
        let name = match button {
            Button::On => fill(gettext("Modo do som: {}, sinal: {}."), &[&saying, &signal.name()]),
            _ => fill(gettext("Modo do som: {}."), &[&saying]),
        };
        self.signal.set_tooltip_text(Some(&tooltip));
        self.signal.update_property(&[
            gtk::accessible::Property::Label(&name),
            gtk::accessible::Property::Description(&signal.meaning()),
        ]);

        // the volume: the program's own in the shared mode; in the exclusive mode the device's own, when it
        // has a control, and otherwise nothing, with the reason
        let device = player.device_volume();
        let volume = player.volume_applies();
        let (live, shown, name, reason) = match (device, volume) {
            (Some(level), _) => (true, level, gettext("Volume do aparelho"), None),
            (None, true) => (true, player.volume(), gettext("Volume do Onda"), None),
            (None, false) => (
                false,
                self.volume.value(),
                gettext("Volume do Onda"),
                Some(if player.exclusive_confirmed() {
                    gettext(
                        "Este aparelho não tem um controle de volume que o Onda possa mexer: o nível é o do próprio aparelho.",
                    )
                } else {
                    gettext("No modo exclusivo o volume do Onda não vale: o nível é o do próprio aparelho.")
                }),
            ),
        };
        self.volume.set_sensitive(live);
        if (self.volume.value() - shown).abs() > 1e-9 {
            self.syncing.set(true);
            self.volume.set_value(shown);
            self.syncing.set(false);
        }
        self.volume
            .set_tooltip_text(Some(reason.as_deref().unwrap_or(&name)));
        self.volume.update_property(&[
            gtk::accessible::Property::Label(&name),
            gtk::accessible::Property::Description(reason.as_deref().unwrap_or("")),
            gtk::accessible::Property::ValueText(&if live {
                format!("{}%", (shown * 100.0).round())
            } else {
                String::new()
            }),
        ]);
        // the name goes on the button inside the menu button, which is what takes the pointer and the focus
        if let Some(inner) = self.volume_button.first_child() {
            inner.set_tooltip_text(Some(reason.as_deref().unwrap_or(&name)));
            inner.update_property(&[gtk::accessible::Property::Label(&name)]);
        }
        self.fit();
    }

    pub fn show_state(&self, state: State) {
        self.state.set(state);
        self.transport.show_state(state);
        self.wave.set_playing(state == State::Playing);
    }

    /// Repeat and shuffle, as the player has them.
    pub fn show_playback(&self, player: &Player) {
        self.transport.show_playback(player.repeat(), player.shuffle());
    }

    /// The button of full screen says what it does: "Tela cheia", or "Sair da tela cheia".
    pub fn show_fullscreen(&self, on: bool) {
        let (icon, name) = if on {
            ("view-restore-symbolic", gettext("Sair da tela cheia"))
        } else {
            ("view-fullscreen-symbolic", gettext("Tela cheia"))
        };
        self.fullscreen.set_icon_name(icon);
        self.fullscreen.set_tooltip_text(Some(&name));
        self.fullscreen
            .update_property(&[gtk::accessible::Property::Label(&name)]);
    }

    pub fn show_track(&self, track: Option<&Track>, can_next: bool, can_previous: bool) {
        match track {
            Some(track) => {
                self.title.set_text(&track.title);
                self.artist.set_text(&track.artist);
                match track.cover.as_deref().and_then(super::large_cover) {
                    Some(cover) => self.cover.set_paintable(Some(&cover)),
                    None => self.cover.set_icon_name(Some(NO_COVER)),
                }
            }
            None => {
                self.title.set_text(&gettext("Nada tocando"));
                self.artist.set_text("");
                self.cover.set_icon_name(Some(NO_COVER));
            }
        }
        // another track: the slider takes its length now, not at the next look at the player, or a click
        // meanwhile would be measured by the length of the track before
        let id = track.map(|track| track.id);
        if !self.frozen.get() && self.measured.replace(id) != id {
            // at the end of the Fila its first track is the current one again, but nothing plays
            let position = (self.state.get() != State::Stopped).then_some(0);
            self.show_position(position, track.and_then(|track| track.duration));
        }
        // a video shows a frame of itself where a cover would be
        let frames = track.is_some_and(|t| t.video) && self.frame.paintable().is_some();
        self.thumb
            .set_visible_child_name(if frames { "quadro" } else { "capa" });
        if self.kind == Kind::Window {
            self.open_now.set_sensitive(track.is_some());
        }
        self.transport.show_track(track.is_some(), can_next, can_previous);
        self.fullscreen.set_sensitive(track.is_some());
        self.mini.set_sensitive(track.is_some());
        self.fit();
    }

    /// Stops the bar from following the player, so that a picture can show a state made up for it.
    pub fn freeze(&self) {
        self.frozen.set(true);
    }

    /// The dot of the Sinal: lit only when the sound reaches the device bit for bit.
    pub fn signal_dot(&self) -> &gtk::Box {
        &self.signal_dot
    }
}
