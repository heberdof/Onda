//! The small floating window: the cover with the title (music) or the video, and over it, while the
//! pointer is on the window or a key is pressed, the controls of the middle of the bar and the way back
//! to the big window. Closing it closes the program, as closing the big window does. Like the big
//! window it has no title strip: its buttons sit over the sky of the cover's colours.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gtk::prelude::*;
use gtk4 as gtk;

use super::{
    aurora::{self, Aurora},
    transport::Transport,
};
use crate::{
    i18n::gettext,
    player::{Player, State},
    track::Track,
};

/// The Wayland application id of the small window; the big window stays `org.koema.Onda`. A compositor
/// that wants to keep the small window on top recognises it by this id.
pub const MINI_APP_ID: &str = "org.koema.Onda.MiniPlayer";

mod wayland {
    use std::ffi::{CString, c_char, c_void};

    use glib::object::ObjectType;
    use glib::prelude::*;
    use gtk4 as gtk;

    unsafe extern "C" {
        // in GTK itself (libgtk-4): the program already links it, so no crate and no lock change is needed
        fn gdk_wayland_toplevel_set_application_id(toplevel: *mut c_void, application_id: *const c_char);
    }

    /// Sets the application id of a window's surface when that surface is a Wayland toplevel. Returns
    /// whether it did; on any other display (X11, Broadway) it does nothing and nothing fails.
    pub fn set_application_id(surface: &gtk::gdk::Surface, id: &str) -> bool {
        if surface.type_().name() != "GdkWaylandToplevel" {
            return false;
        }
        let Ok(id) = CString::new(id) else {
            return false;
        };
        // SAFETY: the surface is alive and, by its type, a GdkWaylandToplevel (a GdkToplevel); the id is
        // a NUL-ended string that GTK copies.
        unsafe { gdk_wayland_toplevel_set_application_id(surface.as_ptr().cast(), id.as_ptr()) };
        true
    }
}

/// Gives a window's surface the application id of the small window when the surface is a Wayland
/// toplevel; returns whether it did (on any other display it does nothing, and nothing fails).
pub fn set_wayland_app_id(window: &gtk::ApplicationWindow) -> bool {
    window
        .surface()
        .is_some_and(|surface| wayland::set_application_id(&surface, MINI_APP_ID))
}

/// Sets the id once the window's surface exists (when it is realized, and again when it is shown, in
/// case the toolkit set its own in between).
fn set_app_id_when_ready(window: &gtk::ApplicationWindow) {
    window.connect_realize(|window| {
        set_wayland_app_id(window);
    });
    window.connect_map(|window| {
        set_wayland_app_id(window);
    });
}

/// What is on the screen when the small window is up: a window of the program's own, and its controls.
#[derive(Clone)]
pub struct Mini {
    pub window: gtk::ApplicationWindow,
    pub transport: Transport,
    /// The way back to the big window.
    pub back: gtk::Button,
    stack: gtk::Stack,
    cover: gtk::Picture,
    placeholder: gtk::Image,
    title: gtk::Label,
    artist: gtk::Label,
    frame: gtk::Picture,
    controls: gtk::Revealer,
    /// Where the track is, as the wave of the big window's bar, which it follows.
    wave: super::wave::Wave,
    /// The sky behind it all, of the cover's colours.
    aurora: Aurora,
    /// The cover the sky took its colours from: they are worked out again only for a new one.
    cover_seen: Rc<RefCell<Option<PathBuf>>>,
}

impl Mini {
    pub fn new(app: &gtk::Application, player: &Player, position: &gtk::Adjustment) -> Self {
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Onda")
            .icon_name(super::APP_ICON)
            .default_width(320)
            .default_height(420)
            .resizable(true)
            .build();
        window.add_css_class("mini");
        set_app_id_when_ready(&window);
        // no strip above the window, as in the big one: its buttons sit over the sky
        let none = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        none.set_visible(false);
        window.set_titlebar(Some(&none));
        let header = gtk::HeaderBar::new();
        header.add_css_class("moldura");
        if let Some(layout) = gtk::Settings::default().and_then(|s| s.gtk_decoration_layout()) {
            header.set_decoration_layout(Some(&super::without_icon(&layout)));
        }
        header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        let aurora = Aurora::new();
        aurora.set_strength(aurora::FULL);

        // music: the cover, with the title and the artist under it
        let cover = gtk::Picture::new();
        cover.set_content_fit(gtk::ContentFit::Cover);
        cover.set_size_request(240, 240);
        cover.set_can_shrink(true);
        cover.set_overflow(gtk::Overflow::Hidden);
        cover.add_css_class("agora-capa");
        let placeholder = gtk::Image::from_icon_name("audio-x-generic-symbolic");
        placeholder.set_pixel_size(96);
        placeholder.add_css_class("status-icon");
        let covers = gtk::Overlay::new();
        covers.set_child(Some(&cover));
        covers.add_overlay(&placeholder);
        covers.set_hexpand(true);
        covers.set_vexpand(true);
        let title = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(24)
            .build();
        title.add_css_class("mini-titulo");
        let artist = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(24)
            .build();
        artist.add_css_class("barra-artista");
        let music = gtk::Box::new(gtk::Orientation::Vertical, 2);
        music.add_css_class("mini-musica");
        music.append(&covers);
        music.append(&title);
        music.append(&artist);
        // the place in the track as in the big window: the wave, and over it the knob one drags to go to
        // another moment
        let wave = super::wave::Wave::new(position);
        let slider = gtk::Scale::new(gtk::Orientation::Horizontal, Some(position));
        slider.set_draw_value(false);
        slider.set_hexpand(true);
        slider.set_valign(gtk::Align::Center);
        slider.add_css_class("onda-posicao");
        slider.update_property(&[gtk::accessible::Property::Label(&gettext("Posição na faixa"))]);
        {
            let player = player.clone();
            slider.connect_change_value(move |slider, _, value| {
                player.seek((value.clamp(0.0, slider.adjustment().upper()) * 1e9) as u64);
                glib::Propagation::Proceed
            });
        }
        let line = gtk::Overlay::new();
        line.set_child(Some(&wave.area));
        line.add_overlay(&slider);
        line.set_margin_top(8);
        music.append(&line);

        // video: the picture, letterboxed on black
        let frame = gtk::Picture::new();
        frame.set_content_fit(gtk::ContentFit::Contain);
        frame.set_can_shrink(true);
        frame.set_hexpand(true);
        frame.set_vexpand(true);
        frame.add_css_class("video-page");

        let stack = gtk::Stack::new();
        stack.add_named(&music, Some("musica"));
        stack.add_named(&frame, Some("video"));

        // over it, when the pointer is there: the middle controls and the way back
        let transport = Transport::new(player);
        // the small window keeps what one reaches for without looking: before, play and next; the rest
        // is in the big window, a click away
        for more in [
            &transport.repeat,
            &transport.back,
            &transport.forward,
            &transport.shuffle,
        ] {
            more.set_visible(false);
        }
        let back = gtk::Button::from_icon_name("window-maximize-symbolic");
        back.add_css_class("ctl");
        let back_name = gettext("Voltar à janela grande");
        back.set_tooltip_text(Some(&back_name));
        back.update_property(&[gtk::accessible::Property::Label(&back_name)]);
        let row = gtk::Box::new(gtk::Orientation::Vertical, 4);
        row.add_css_class("mini-controles");
        row.append(&transport.root);
        back.set_halign(gtk::Align::Center);
        row.append(&back);
        let controls = gtk::Revealer::new();
        controls.set_child(Some(&row));
        controls.set_reveal_child(false);
        controls.set_valign(gtk::Align::End);
        controls.set_halign(gtk::Align::Fill);
        // they appear at once: a small window answers the pointer without a pause
        controls.set_transition_type(gtk::RevealerTransitionType::None);
        // the buttons of the window over the top: over the sky above the cover, over the video itself
        header.set_valign(gtk::Align::Start);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&aurora));
        overlay.add_overlay(&stack);
        overlay.set_measure_overlay(&stack, true);
        overlay.add_overlay(&header);
        overlay.add_overlay(&controls);
        window.set_child(Some(&overlay));

        let mini = Self {
            window,
            transport,
            back,
            stack,
            cover,
            placeholder,
            title,
            artist,
            frame,
            controls,
            wave,
            aurora,
            cover_seen: Rc::default(),
        };
        mini.wire(&overlay);
        mini
    }

    /// The controls show while the pointer is over the window or a key is pressed in it, and go with the pointer.
    fn wire(&self, overlay: &gtk::Overlay) {
        let motion = gtk::EventControllerMotion::new();
        let controls = self.controls.clone();
        motion.connect_enter(move |_, _, _| controls.set_reveal_child(true));
        let controls = self.controls.clone();
        motion.connect_leave(move |_| controls.set_reveal_child(false));
        overlay.add_controller(motion);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let controls = self.controls.clone();
        keys.connect_key_pressed(move |_, _, _, _| {
            controls.set_reveal_child(true);
            glib::Propagation::Proceed
        });
        self.window.add_controller(keys);
    }

    pub fn controls_shown(&self) -> bool {
        self.controls.reveals_child()
    }

    pub fn show_state(&self, state: State) {
        self.transport.show_state(state);
        self.wave.set_playing(state == State::Playing);
        self.aurora.set_playing(state == State::Playing);
    }

    /// What the window shows of the track: the cover and the words, or the video.
    pub fn show_track(
        &self,
        track: Option<&Track>,
        picture: Option<&gtk::gdk::Paintable>,
        can_next: bool,
        can_previous: bool,
    ) {
        let video = track.is_some_and(|t| t.video) && picture.is_some();
        self.frame.set_paintable(picture.filter(|_| video));
        self.stack
            .set_visible_child_name(if video { "video" } else { "musica" });
        if video {
            self.window.add_css_class("mini-video");
        } else {
            self.window.remove_css_class("mini-video");
        }
        let cover = track.and_then(|t| t.cover.as_ref());
        let shown = cover.and_then(|path| super::large_cover(path));
        self.cover.set_paintable(shown.as_ref());
        self.placeholder.set_visible(shown.is_none());
        if cover != self.cover_seen.borrow().as_ref() {
            self.aurora
                .set_colours(cover.and_then(|path| aurora::colours_of(path)));
            *self.cover_seen.borrow_mut() = cover.cloned();
        }
        let title = track.map(|t| t.title.as_str()).unwrap_or("");
        if self.title.text() != title && self.window.is_mapped() {
            super::agora::come_in(&[self.cover.upcast_ref()]);
        }
        self.title.set_text(title);
        self.artist
            .set_text(track.map(|t| t.artist.as_str()).unwrap_or(""));
        self.window
            .set_title(Some(if title.is_empty() { "Onda" } else { title }));
        // over the cover, not over the title, the artist and the wave under it
        self.controls.set_margin_bottom(if video { 0 } else { 82 });
        // as wide as the cover, which stands 16 from the sides; a video fills the window
        self.controls.set_margin_start(if video { 0 } else { 16 });
        self.controls.set_margin_end(if video { 0 } else { 16 });
        self.transport.show_track(track.is_some(), can_next, can_previous);
    }
}
