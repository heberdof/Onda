//! "Reproduzindo agora", without the side bar: the cover in the middle with the words under it, over the
//! window's sky of the cover's own colours (see [`Aurora`]), at its brightest here. A new track comes in once: its words go from
//! blurred to sharp and the cover fades in. With the words of the song beside its file, the
//! cover goes to the left and they are at its right, or under it in a narrow window.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};

use gtk::prelude::*;
use gtk4 as gtk;

use super::{
    aurora::{Aurora, colours_of},
    lyrics::Lyrics,
};
use crate::{
    i18n::gettext,
    player::{Player, State},
    track::Track,
};

#[derive(Clone)]
pub struct Agora {
    pub root: gtk::Box,
    pub back: gtk::Button,
    aurora: Aurora,
    cover: gtk::Image,
    /// The cover the sky has the colours of.
    cover_seen: Rc<RefCell<Option<PathBuf>>>,
    placeholder: gtk::Image,
    words: gtk::Box,
    title: gtk::Label,
    artist: gtk::Label,
    album: gtk::Label,
    /// The cover with the words under it, or beside it in a narrow window; and the lyrics after them.
    column: gtk::Box,
    body: gtk::Box,
    pub lyrics: Lyrics,
    narrow: Rc<Cell<bool>>,
}

impl Agora {
    pub fn new(aurora: &Aurora, player: &Player) -> Self {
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
        column.set_hexpand(true);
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
        let lyrics = Lyrics::new(player);
        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.append(&column);
        body.append(&lyrics.root);
        page.append(&body);
        Self {
            root: page,
            back,
            aurora: aurora.clone(),
            cover,
            cover_seen: Rc::default(),
            placeholder,
            words,
            title,
            artist,
            album,
            column,
            body,
            lyrics,
            narrow: Rc::default(),
        }
    }

    pub fn show_track(&self, track: Option<&Track>) {
        let changed = self.title.text() != track.map(|t| t.title.as_str()).unwrap_or("")
            || self.artist.text() != track.map(|t| t.artist.as_str()).unwrap_or("");
        let cover = track.and_then(|t| t.cover.as_ref());
        let picture = cover.and_then(|path| super::large_cover(path));
        self.cover.set_paintable(picture.as_ref());
        self.placeholder.set_visible(picture.is_none());
        if cover != self.cover_seen.borrow().as_ref() {
            self.aurora.set_colours(cover.and_then(|path| colours_of(path)));
            *self.cover_seen.borrow_mut() = cover.cloned();
        }
        self.title.set_text(track.map(|t| t.title.as_str()).unwrap_or(""));
        self.artist
            .set_text(track.map(|t| t.artist.as_str()).unwrap_or(""));
        self.album.set_text(track.map(|t| t.album.as_str()).unwrap_or(""));
        if changed && self.root.is_mapped() {
            come_in(&[self.words.upcast_ref(), self.cover.upcast_ref()]);
        }
        self.lyrics.show_track(track);
        self.arrange();
    }

    /// Whether the window has no room for the cover and the lyrics side by side.
    pub fn show_narrow(&self, narrow: bool) {
        if self.narrow.replace(narrow) != narrow {
            self.arrange();
        }
    }

    /// The place of everything: with no lyrics the cover is in the middle, however narrow the window is.
    fn arrange(&self) {
        use gtk::{Align, Justification, Orientation};
        let with = self.lyrics.root.get_visible();
        let small = with && self.narrow.get();
        if with {
            self.root.add_css_class("com-letra");
        } else {
            self.root.remove_css_class("com-letra");
        }
        let (across, along) = (Orientation::Horizontal, Orientation::Vertical);
        self.body.set_orientation(if small { along } else { across });
        self.column.set_orientation(if small { across } else { along });
        self.column.set_spacing(if small { 20 } else { 0 });
        self.column.set_hexpand(!with);
        self.column.set_vexpand(!small);
        self.column
            .set_halign(if with { Align::Start } else { Align::Center });
        self.column.set_margin_start(if with && !small { 64 } else { 32 });
        self.column.set_margin_bottom(if small { 16 } else { 32 });
        self.column.set_margin_top(if small { 16 } else { 0 });
        self.cover.set_pixel_size(if small { 112 } else { 320 });
        self.placeholder.set_pixel_size(if small { 40 } else { 96 });
        self.words.set_margin_top(if small { 0 } else { 28 });
        self.words
            .set_valign(if small { Align::Center } else { Align::Fill });
        for (words, letters) in [(&self.title, 28), (&self.artist, 36), (&self.album, 40)] {
            words.set_justify(if with {
                Justification::Left
            } else {
                Justification::Center
            });
            words.set_xalign(if with { 0.0 } else { 0.5 });
            // beside the lyrics they are as wide as the cover
            words.set_max_width_chars(if with && !small { 20 } else { letters });
        }
        // under the cover, its words begin where the cover does
        self.lyrics.root.set_margin_start(if small { 4 } else { 48 });
        self.lyrics.show_under(small);
        self.lyrics.root.set_margin_end(if small { 16 } else { 48 });
        self.lyrics.root.set_margin_bottom(if small { 0 } else { 32 });
    }

    pub fn show_state(&self, state: State) {
        self.aurora.set_playing(state == State::Playing);
        self.lyrics.follow(true);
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
