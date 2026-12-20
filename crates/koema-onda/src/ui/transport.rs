//! The controls of the middle of the bar: repeat, ten seconds back, previous, play and pause, next, ten
//! seconds forward, shuffle. The bar of the window, the bar over the video and the small window each
//! have their own, all the same.

use gtk::prelude::*;
use gtk4 as gtk;

use crate::{
    i18n::gettext,
    player::{Player, Repeat, State},
};

/// How far the two buttons of the middle jump.
pub const JUMP_SECONDS: i64 = 10;

#[derive(Clone)]
pub struct Transport {
    pub root: gtk::Box,
    pub repeat: gtk::Button,
    pub back: gtk::Button,
    pub previous: gtk::Button,
    pub play: gtk::Button,
    pub next: gtk::Button,
    pub forward: gtk::Button,
    pub shuffle: gtk::Button,
}

fn named(button: &gtk::Button, name: &str) {
    button.set_tooltip_text(Some(name));
    button.update_property(&[gtk::accessible::Property::Label(name)]);
}

fn icon_button(icon: &str, name: &str, classes: &[&str]) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    for class in classes {
        button.add_css_class(class);
    }
    named(&button, name);
    button
}

/// A button of ten seconds: the arrow and the number, so that it is told from the one for the track.
fn jump_button(icon: &str, name: &str) -> gtk::Button {
    let button = gtk::Button::new();
    let inside = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    // the arrow and the number in the middle of the button, however wide it is
    inside.set_halign(gtk::Align::Center);
    inside.append(&gtk::Image::from_icon_name(icon));
    let number = gtk::Label::new(Some("10"));
    number.add_css_class("ctl-salto");
    inside.append(&number);
    button.set_child(Some(&inside));
    button.add_css_class("ctl");
    named(&button, name);
    button
}

impl Transport {
    pub fn new(player: &Player) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        root.add_css_class("transporte");
        root.set_halign(gtk::Align::Center);
        root.set_valign(gtk::Align::Center);
        let repeat = icon_button("media-playlist-repeat-symbolic", "", &["ctl"]);
        let back = jump_button("media-seek-backward-symbolic", &gettext("Voltar 10 segundos"));
        let previous = icon_button(
            "media-skip-backward-symbolic",
            &gettext("Faixa anterior"),
            &["ctl"],
        );
        let play = icon_button(
            "media-playback-start-symbolic",
            &gettext("Tocar"),
            &["ctl", "ctl-tocar"],
        );
        let next = icon_button("media-skip-forward-symbolic", &gettext("Próxima faixa"), &["ctl"]);
        let forward = jump_button("media-seek-forward-symbolic", &gettext("Avançar 10 segundos"));
        let shuffle = icon_button("media-playlist-shuffle-symbolic", "", &["ctl"]);
        for button in [&repeat, &back, &previous, &play, &next, &forward, &shuffle] {
            // each at its own height, so that the shape lit under the pointer is round, not stretched to
            // the height of the play button
            button.set_valign(gtk::Align::Center);
            root.append(button);
        }
        let this = Self {
            root,
            repeat,
            back,
            previous,
            play,
            next,
            forward,
            shuffle,
        };
        this.wire(player);
        this.show_playback(player.repeat(), player.shuffle());
        this
    }

    fn wire(&self, player: &Player) {
        let p = player.clone();
        self.play.connect_clicked(move |_| p.toggle());
        let p = player.clone();
        self.next.connect_clicked(move |_| p.next());
        let p = player.clone();
        self.previous.connect_clicked(move |_| p.previous());
        let p = player.clone();
        self.back.connect_clicked(move |_| p.skip(-JUMP_SECONDS));
        let p = player.clone();
        self.forward.connect_clicked(move |_| p.skip(JUMP_SECONDS));
        let p = player.clone();
        self.repeat.connect_clicked(move |_| {
            p.cycle_repeat();
        });
        let p = player.clone();
        self.shuffle.connect_clicked(move |_| {
            p.toggle_shuffle();
        });
    }

    pub fn show_state(&self, state: State) {
        let (icon, name) = match state {
            State::Playing => ("media-playback-pause-symbolic", gettext("Pausar")),
            _ => ("media-playback-start-symbolic", gettext("Tocar")),
        };
        self.play.set_icon_name(icon);
        named(&self.play, &name);
    }

    pub fn show_track(&self, has_track: bool, can_next: bool, can_previous: bool) {
        self.play.set_sensitive(has_track);
        self.back.set_sensitive(has_track);
        self.forward.set_sensitive(has_track);
        self.next.set_sensitive(can_next);
        self.previous.set_sensitive(can_previous);
    }

    /// The words and the look of repeat and shuffle, as the player has them: what each says is its state.
    pub fn show_playback(&self, repeat: Repeat, shuffle: bool) {
        let (icon, name) = match repeat {
            Repeat::Off => ("media-playlist-repeat-symbolic", gettext("Repetir: desligado")),
            Repeat::Queue => ("media-playlist-repeat-symbolic", gettext("Repetir: a Fila")),
            Repeat::Track => ("media-playlist-repeat-song-symbolic", gettext("Repetir: a faixa")),
        };
        self.repeat.set_icon_name(icon);
        named(&self.repeat, &name);
        let name = if shuffle {
            gettext("Aleatório: ligado")
        } else {
            gettext("Aleatório: desligado")
        };
        named(&self.shuffle, &name);
        for (button, on) in [(&self.repeat, repeat != Repeat::Off), (&self.shuffle, shuffle)] {
            if on {
                button.add_css_class("ligado");
            } else {
                button.remove_css_class("ligado");
            }
        }
    }
}
