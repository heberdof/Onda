//! "Reproduzindo agora", without the side bar: the cover in the middle with the words under it, over the
//! window's sky of the cover's own colours (see [`Aurora`]), at its brightest here. A new track comes in once: its words go from
//! blurred to sharp and the cover fades in. The place of the lyrics stays for a later stage.

use gtk::prelude::*;
use gtk4 as gtk;

use super::aurora::{Aurora, colours_of};
use crate::{i18n::gettext, player::State, track::Track};

#[derive(Clone)]
pub struct Agora {
    pub root: gtk::Box,
    pub back: gtk::Button,
    aurora: Aurora,
    cover: gtk::Image,
    placeholder: gtk::Image,
    words: gtk::Box,
    title: gtk::Label,
    artist: gtk::Label,
    album: gtk::Label,
}

impl Agora {
    pub fn new(aurora: &Aurora) -> Self {
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.add_css_class("agora");
        let back = gtk::Button::new();
        let inside = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        inside.append(&gtk::Image::from_icon_name("go-previous-symbolic"));
        inside.append(&gtk::Label::new(Some(&gettext("Voltar"))));
        back.set_child(Some(&inside));
        back.add_css_class("flat");
        back.set_halign(gtk::Align::Start);
        back.set_margin_start(16);
        back.set_margin_top(16);
        page.append(&back);

        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.set_halign(gtk::Align::Center);
        column.set_valign(gtk::Align::Center);
        column.set_vexpand(true);
        column.set_margin_start(32);
        column.set_margin_end(32);
        column.set_margin_bottom(32);
        let frame = gtk::Overlay::new();
        let cover = gtk::Image::new();
        cover.set_pixel_size(320);
        cover.set_overflow(gtk::Overflow::Hidden);
        cover.add_css_class("agora-capa");
        let placeholder = gtk::Image::from_icon_name("audio-x-generic-symbolic");
        placeholder.set_pixel_size(96);
        placeholder.add_css_class("status-icon");
        frame.set_child(Some(&cover));
        frame.add_overlay(&placeholder);
        frame.set_halign(gtk::Align::Center);
        column.append(&frame);

        let words = gtk::Box::new(gtk::Orientation::Vertical, 4);
        words.add_css_class("agora-palavras");
        words.set_margin_top(28);
        let title = gtk::Label::builder()
            .justify(gtk::Justification::Center)
            .wrap(true)
            .max_width_chars(28)
            .build();
        title.add_css_class("agora-titulo");
        let artist = gtk::Label::builder()
            .justify(gtk::Justification::Center)
            .wrap(true)
            .max_width_chars(36)
            .build();
        artist.add_css_class("agora-artista");
        let album = gtk::Label::builder()
            .justify(gtk::Justification::Center)
            .wrap(true)
            .max_width_chars(40)
            .build();
        album.add_css_class("agora-album");
        words.append(&title);
        words.append(&artist);
        words.append(&album);
        column.append(&words);
        page.append(&column);
        Self {
            root: page,
            back,
            aurora: aurora.clone(),
            cover,
            placeholder,
            words,
            title,
            artist,
            album,
        }
    }

    pub fn show_track(&self, track: Option<&Track>) {
        let changed = self.title.text() != track.map(|t| t.title.as_str()).unwrap_or("")
            || self.artist.text() != track.map(|t| t.artist.as_str()).unwrap_or("");
        let cover = track.and_then(|t| t.cover.as_ref());
        match cover {
            Some(path) => self.cover.set_from_file(Some(path)),
            None => self.cover.clear(),
        }
        self.aurora.set_colours(cover.and_then(|path| colours_of(path)));
        self.placeholder.set_visible(cover.is_none());
        self.title.set_text(track.map(|t| t.title.as_str()).unwrap_or(""));
        self.artist
            .set_text(track.map(|t| t.artist.as_str()).unwrap_or(""));
        self.album.set_text(track.map(|t| t.album.as_str()).unwrap_or(""));
        if changed && self.root.is_mapped() {
            come_in(&[self.words.upcast_ref(), self.cover.upcast_ref()]);
        }
    }

    pub fn show_state(&self, state: State) {
        self.aurora.set_playing(state == State::Playing);
    }
}

/// The one moment of motion when a new track comes: the new words start blurred and low and the cover
/// faded, and they settle at once into place through the transition of the style sheet (none when the
/// system asks for no motion).
pub fn come_in(parts: &[&gtk::Widget]) {
    for part in parts {
        part.add_css_class("entrando");
        // the next frame: the start is drawn once, then the transition runs to the resting look
        part.add_tick_callback(|part, _| {
            part.remove_css_class("entrando");
            glib::ControlFlow::Break
        });
    }
}
