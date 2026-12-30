//! Onda's settings page. Today it holds the part "Som": the output mode (shared or exclusive), the device
//! of the exclusive mode, chosen from a list, and the switch that says whether that device takes DSD as DoP.
//!
//! The list comes from the player's lister, asked when the page is shown and not before; choosing is
//! written to the settings file by the player, which also decides when it takes hold (see
//! `Player::choose_device`).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk::prelude::*;
use gtk4 as gtk;
use onda_exclusivo::Listed;

use crate::{
    config::SaveError,
    devices::{self, Row},
    i18n::{fill, gettext},
    player::{Button, Choice, Player},
};

#[derive(Clone)]
pub struct SettingsPage {
    pub root: gtk::ScrolledWindow,
    body: gtk::Box,
    /// The output mode, a group of two radio buttons: the shared mode and the exclusive mode.
    pub shared: gtk::CheckButton,
    pub exclusive: gtk::CheckButton,
    exclusive_note: gtk::Label,
    /// The rows of the list, a group of radio buttons: one chosen, or none.
    pub list: gtk::Box,
    /// What the page says when no device is listed.
    pub empty: gtk::Label,
    /// A word about the choice: it waits, or it could not be written.
    pub message: gtk::Label,
    pub dop: gtk::Switch,
    dop_note: gtk::Label,
    player: Player,
    /// What the lister gave when the page was last shown.
    listing: Rc<RefCell<Vec<Listed>>>,
    rows: Rc<RefCell<Vec<(Row, gtk::CheckButton)>>>,
    /// Set while the page moves its own widgets, so that doing so is not taken as the person's choice.
    quiet: Rc<Cell<bool>>,
    /// Why the last choice was not written, until something else is chosen.
    failure: Rc<RefCell<Option<String>>>,
    /// The person asked for the exclusive mode with no device chosen: the page says what is missing.
    needs_device: Rc<Cell<bool>>,
}

impl SettingsPage {
    pub fn new(player: &Player) -> Self {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 16);
        body.add_css_class("page");
        let title = gtk::Label::builder()
            .label(gettext("Configurações"))
            .xalign(0.0)
            .build();
        title.add_css_class("page-title");
        // the name of the program is already at the top of the side layer
        let head = gtk::Box::new(gtk::Orientation::Vertical, 4);
        head.append(&title);
        body.append(&head);

        // Som
        let sound = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let section = gtk::Label::builder().label(gettext("Som")).xalign(0.0).build();
        section.add_css_class("section-title");
        let mode_name = gettext("Modo de saída do som");
        let mode_note = gtk::Label::builder().label(&mode_name).xalign(0.0).build();
        mode_note.add_css_class("linha-nota");
        sound.append(&section);
        sound.append(&mode_note);
        let mode_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .accessible_role(gtk::AccessibleRole::RadioGroup)
            .build();
        mode_card.add_css_class("card");
        mode_card.add_css_class("linhas");
        mode_card.set_overflow(gtk::Overflow::Hidden);
        mode_card.update_property(&[gtk::accessible::Property::Label(&mode_name)]);
        let option = |name: String, note: &gtk::Label| {
            let check = gtk::CheckButton::new();
            check.add_css_class("linha-config");
            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let title = gtk::Label::builder().label(&name).xalign(0.0).wrap(true).build();
            title.add_css_class("linha-titulo");
            note.add_css_class("linha-nota");
            note.set_xalign(0.0);
            note.set_wrap(true);
            text.append(&title);
            text.append(note);
            check.set_child(Some(&text));
            check.update_property(&[gtk::accessible::Property::Label(&name)]);
            super::let_a_reader_press(&check);
            check
        };
        let shared_note = gtk::Label::new(Some(&gettext(
            "O som passa pela mistura do sistema, com o volume do Onda.",
        )));
        let shared = option(gettext("Modo compartilhado"), &shared_note);
        let exclusive_note = gtk::Label::new(None);
        let exclusive = option(gettext("Modo exclusivo"), &exclusive_note);
        exclusive.set_group(Some(&shared));
        shared.set_active(true);
        mode_card.append(&shared);
        mode_card.append(&exclusive);
        sound.append(&mode_card);

        let device_name = gettext("Aparelho do modo exclusivo");
        let device_note = gtk::Label::builder().label(&device_name).xalign(0.0).build();
        device_note.add_css_class("linha-nota");
        sound.append(&device_note);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("card");
        card.add_css_class("linhas");
        card.set_overflow(gtk::Overflow::Hidden);
        let list = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .accessible_role(gtk::AccessibleRole::RadioGroup)
            .build();
        list.update_property(&[gtk::accessible::Property::Label(&device_name)]);
        let empty = gtk::Label::builder().xalign(0.0).wrap(true).build();
        empty.add_css_class("linha-config");
        empty.add_css_class("linha-nota");
        card.append(&list);
        card.append(&empty);
        sound.append(&card);

        let message = gtk::Label::builder().xalign(0.0).wrap(true).build();
        message.add_css_class("mensagem");
        message.set_visible(false);
        message.set_accessible_role(gtk::AccessibleRole::Alert);
        sound.append(&message);

        // the switch of DoP, for the chosen device
        let dop_card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        dop_card.add_css_class("card");
        dop_card.add_css_class("linhas");
        dop_card.set_overflow(gtk::Overflow::Hidden);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        line.add_css_class("linha-config");
        let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        texts.set_hexpand(true);
        texts.set_valign(gtk::Align::Center);
        let dop_title = gtk::Label::builder()
            .label(gettext("Este aparelho aceita DoP"))
            .xalign(0.0)
            .wrap(true)
            .build();
        dop_title.add_css_class("linha-titulo");
        let dop_note = gtk::Label::builder().xalign(0.0).wrap(true).build();
        dop_note.add_css_class("linha-nota");
        texts.append(&dop_title);
        texts.append(&dop_note);
        let dop = gtk::Switch::new();
        dop.set_valign(gtk::Align::Center);
        dop.set_halign(gtk::Align::End);
        line.append(&texts);
        line.append(&dop);
        dop_card.append(&line);
        sound.append(&dop_card);
        body.append(&sound);

        let root = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .vexpand(true)
            .child(&body)
            .build();
        let page = Self {
            root,
            body,
            shared,
            exclusive,
            exclusive_note,
            needs_device: Rc::default(),
            list,
            empty,
            message,
            dop,
            dop_note,
            player: player.clone(),
            listing: Rc::default(),
            rows: Rc::default(),
            quiet: Rc::default(),
            failure: Rc::default(),
        };
        let this = page.clone();
        page.dop.connect_active_notify(move |switch| {
            if !this.quiet.get() {
                this.set_dop(switch.is_active());
            }
        });
        // choosing "Modo exclusivo" goes the way it always went: the warning, the device, the question
        let this = page.clone();
        page.exclusive.connect_toggled(move |check| {
            if check.is_active() && !this.quiet.get() {
                this.want_exclusive();
            }
        });
        let this = page.clone();
        page.shared.connect_toggled(move |check| {
            if check.is_active() && !this.quiet.get() {
                this.needs_device.set(false);
                this.player.set_exclusive(false);
                this.show_state();
            }
        });
        page.show_state();
        page
    }

    /// The person chose the exclusive mode: with no device named it says what is missing and stays in the
    /// shared mode; otherwise the player takes it from here (the volume warning, the device when the music
    /// plays, the question about the tracks the device refuses).
    fn want_exclusive(&self) {
        if self.player.exclusive_available() {
            self.needs_device.set(false);
            self.player.set_exclusive(true);
        } else {
            self.needs_device.set(true);
        }
        self.show_state();
    }

    /// The two options follow the mode the player is in, and the note under "Modo exclusivo" says what
    /// that mode is.
    pub fn show_mode(&self) {
        let button = self.player.exclusive_button();
        self.quiet.set(true);
        self.exclusive.set_active(button != Button::Off);
        self.shared.set_active(button == Button::Off);
        self.quiet.set(false);
        let mut note = gettext(
            "O som vai direto ao aparelho, sem a mistura do sistema. O volume passa a ser o do aparelho.",
        );
        if button == Button::Asked {
            note = gettext(
                "O aparelho ainda não é do Onda: ele é pedido quando a música toca. Escolha o modo compartilhado para voltar.",
            );
        }
        let video = gettext("O vídeo toca sempre pelo modo compartilhado.");
        self.exclusive_note.set_text(&format!("{note} {video}"));
        self.exclusive
            .update_property(&[gtk::accessible::Property::Description(
                &self.exclusive_note.text(),
            )]);
    }

    /// Puts one more section at the end of the page.
    pub fn append(&self, section: &impl IsA<gtk::Widget>) {
        self.body.append(section);
    }

    /// The page is shown: the lister is asked now, and the list drawn from its answer.
    pub fn refresh(&self) {
        *self.listing.borrow_mut() = self.player.list_devices();
        self.rebuild();
        self.show_state();
    }

    /// The page follows the player: what is chosen, what waits, what the DoP switch says.
    pub fn show_state(&self) {
        self.show_mode();
        let chosen = self.player.chosen_settings();
        let wanted = devices::rows(&self.listing.borrow(), chosen.device.as_deref());
        let same = {
            let rows = self.rows.borrow();
            rows.len() == wanted.len()
                && rows
                    .iter()
                    .zip(&wanted)
                    .all(|((row, _), now)| row.name == now.name)
        };
        if !same {
            // the row of a device the file named and the list lacks comes and goes with the choice;
            // the rows are drawn again once the signal that asked for it has returned
            let page = self.clone();
            glib::idle_add_local_once(move || {
                page.rebuild();
                page.show_state();
            });
            return;
        }
        self.quiet.set(true);
        for ((row, check), now) in self.rows.borrow_mut().iter_mut().zip(&wanted) {
            *row = now.clone();
            check.set_active(now.chosen);
            if now.chosen {
                check.add_css_class("aparelho-escolhido");
            } else {
                check.remove_css_class("aparelho-escolhido");
            }
        }
        self.empty.set_visible(wanted.is_empty());
        self.empty.set_text(&gettext(
            "O Onda não achou nenhum aparelho de som para o modo exclusivo. Ligue um aparelho e abra esta página de novo.",
        ));
        self.list.set_visible(!wanted.is_empty());

        // DoP, for the chosen device
        let label = chosen.device.as_deref().map(|name| self.label_of(&wanted, name));
        self.dop.set_sensitive(label.is_some());
        self.dop.set_active(chosen.dop);
        let note = match &label {
            Some(label) => fill(
                gettext(
                    "{}. Ligue só se souber que ele entende DoP: um aparelho que não entende toca o DSD como ruído. Desligado, os arquivos DSD vão pelo modo compartilhado.",
                ),
                &[label],
            ),
            None => gettext("Escolha um aparelho acima para decidir sobre o DoP."),
        };
        self.dop_note.set_text(&note);
        let name = gettext("Este aparelho aceita DoP");
        self.dop.update_property(&[
            gtk::accessible::Property::Label(&name),
            gtk::accessible::Property::Description(&note),
        ]);
        self.quiet.set(false);

        // a word about the choice
        let text = match (self.failure.borrow().clone(), self.player.choice_waits()) {
            (Some(failure), _) => failure,
            (None, _) if self.needs_device.get() && !self.player.exclusive_available() => {
                gettext("O modo exclusivo precisa de um aparelho. Escolha um na lista abaixo.")
            }
            (None, true) => {
                let playing = self
                    .player
                    .exclusive_device()
                    .map(|name| self.label_of(&wanted, &name))
                    .unwrap_or_default();
                fill(
                    gettext(
                        "O modo exclusivo está ligado: a escolha ficou gravada e vale quando ele for ligado de novo. Até lá o Onda toca em {}.",
                    ),
                    &[&playing],
                )
            }
            (None, false) => String::new(),
        };
        // (the page is drawn again at each change, and says it once)
        if self.message.text() != text {
            super::announce(&self.root, &text);
        }
        self.message.set_text(&text);
        self.message.set_visible(!text.is_empty());
    }

    /// The name to show for a device: its label in the list, or the name the file gives.
    fn label_of(&self, rows: &[Row], name: &str) -> String {
        rows.iter()
            .find(|row| row.name == name)
            .map(|row| row.label.clone())
            .unwrap_or_else(|| name.to_owned())
    }

    /// Draws the list again from the last listing and the file's device.
    fn rebuild(&self) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let chosen = self.player.chosen_settings();
        let rows = devices::rows(&self.listing.borrow(), chosen.device.as_deref());
        let mut kept = Vec::new();
        let mut first: Option<gtk::CheckButton> = None;
        self.quiet.set(true);
        for row in rows {
            let check = gtk::CheckButton::new();
            match &first {
                Some(first) => check.set_group(Some(first)),
                None => first = Some(check.clone()),
            }
            check.add_css_class("linha-config");
            if !row.found {
                check.add_css_class("nao-achado");
            }
            let info = self.info_of(&row);
            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let name = gtk::Label::builder()
                .label(&row.label)
                .xalign(0.0)
                .wrap(true)
                .build();
            name.add_css_class("linha-titulo");
            text.append(&name);
            let about = gtk::Label::builder().label(&info).xalign(0.0).wrap(true).build();
            about.add_css_class("linha-nota");
            about.set_visible(!info.is_empty());
            text.append(&about);
            check.set_child(Some(&text));
            check.update_property(&[
                gtk::accessible::Property::Label(&row.label),
                gtk::accessible::Property::Description(&info),
            ]);
            check.set_active(row.chosen);
            super::let_a_reader_press(&check);
            let this = self.clone();
            let device = row.name.clone();
            check.connect_toggled(move |check| {
                if check.is_active() && !this.quiet.get() {
                    this.choose(&device);
                }
            });
            self.list.append(&check);
            kept.push((row, check));
        }
        self.quiet.set(false);
        *self.rows.borrow_mut() = kept;
    }

    /// The second line of a row: what kind it is and, for a device Onda opened in this session, what it
    /// took; a device the list lacks says so.
    fn info_of(&self, row: &Row) -> String {
        if !row.found {
            return gettext("Não encontrado agora");
        }
        let mut parts: Vec<String> = row.kind.map(devices::kind_text).into_iter().collect();
        if let Some(text) = self
            .player
            .accepted_by(&row.name)
            .as_ref()
            .and_then(devices::accepts_text)
        {
            parts.push(text);
        }
        parts.join(" · ")
    }

    /// The person chose a device.
    fn choose(&self, name: &str) {
        self.needs_device.set(false);
        let result = self.player.choose_device(name);
        self.took(result);
    }

    /// The person moved the DoP switch.
    fn set_dop(&self, on: bool) {
        let result = self.player.set_dop(on);
        self.took(result);
    }

    fn took(&self, result: Result<Choice, SaveError>) {
        *self.failure.borrow_mut() = result.err().map(not_saved);
        // what the player says is what is on the page: a choice that was not written is taken back
        self.show_state();
    }
}

/// Why a choice was not written in the settings file.
pub(super) fn not_saved(error: SaveError) -> String {
    match error {
        SaveError::Unreadable => gettext(
            "O arquivo de configurações do Onda tem um erro e não foi mexido. Corrija ou apague o arquivo onda/config.toml e escolha de novo.",
        ),
        SaveError::NoFolder => gettext("O Onda não sabe onde guardar as configurações. Nada mudou."),
        SaveError::Write(why) => fill(
            gettext("Não foi possível gravar a escolha ({}). Nada mudou."),
            &[&why.to_string()],
        ),
    }
}
