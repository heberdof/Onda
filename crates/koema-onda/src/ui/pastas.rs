//! The section "Biblioteca" of the settings: the folders of the library, each with what is known of it, and what puts
//! one in and takes one out. No file of the person is touched.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
};

use gtk::{gdk, gio, prelude::*};
use gtk4 as gtk;

use super::{Biblioteca, NotAdded, SecondClick, announce, fila::button, settings::not_saved};
use crate::{
    config::SaveError,
    folders::{Refusal, Shown},
    i18n::{fill, gettext, ngettext},
    indexer::NoFolder,
    intake::{Intake, is_dismissed},
};

#[derive(Clone)]
pub struct FoldersSection(Rc<Inner>);

struct Inner {
    root: gtk::Box,
    card: gtk::Box,
    none: gtk::Label,
    /// What Onda did not understand of the list in the settings file, for as long as that is so.
    unclear: gtk::Label,
    rows: RefCell<Vec<Line>>,
    message: gtk::Label,
    add: gtk::Button,
    biblioteca: Biblioteca,
    second_click: Rc<SecondClick>,
    /// Whether the list of folders is known, all or in part.
    known: Cell<bool>,
    /// Whether the chooser is open.
    choosing: Cell<bool>,
}

/// The row of one folder.
struct Line {
    path: PathBuf,
    root: gtk::Box,
    about: gtk::Label,
    remove: gtk::Button,
}

impl FoldersSection {
    pub fn new(biblioteca: &Biblioteca, second_click: &Rc<SecondClick>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let name = gettext("Biblioteca");
        let title = label(&name, "section-title");
        let note = label(
            &gettext(
                "O Onda procura músicas e vídeos nestas pastas. Ele só lê os arquivos: não muda nem apaga nenhum.",
            ),
            "linha-nota",
        );
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .accessible_role(gtk::AccessibleRole::List)
            .overflow(gtk::Overflow::Hidden)
            .build();
        card.add_css_class("card");
        card.add_css_class("linhas");
        card.update_property(&[gtk::accessible::Property::Label(&name)]);
        let none = label(
            &gettext("Nenhuma pasta. Adicione uma para o Onda encontrar suas músicas."),
            "linha-nota",
        );
        none.add_css_class("linha-config");
        card.append(&none);
        let unclear = label("", "mensagem");
        unclear.set_visible(false);
        unclear.set_accessible_role(gtk::AccessibleRole::Alert);
        let message = label("", "mensagem");
        message.set_visible(false);
        message.set_accessible_role(gtk::AccessibleRole::Alert);
        let add = button(&gettext("Adicionar pasta…"));
        add.add_css_class("pilula");
        add.set_halign(gtk::Align::Start);
        root.append(&title);
        root.append(&note);
        root.append(&unclear);
        root.append(&card);
        root.append(&message);
        root.append(&add);

        let section = Self(Rc::new(Inner {
            root,
            card,
            none,
            unclear,
            rows: RefCell::default(),
            message,
            add,
            biblioteca: biblioteca.clone(),
            second_click: second_click.clone(),
            known: Cell::new(true),
            choosing: Cell::default(),
        }));
        section.watch_keys();
        let this = Rc::downgrade(&section.0);
        section.0.add.connect_clicked(move |_| {
            if let Some(this) = this.upgrade().map(Self) {
                this.choose();
            }
        });
        let this = Rc::downgrade(&section.0);
        biblioteca.connect_folders(move || {
            // out of sight, it is drawn when it is shown
            if let Some(this) = this.upgrade().map(Self).filter(|this| this.0.root.is_mapped()) {
                this.draw();
            }
        });
        section
    }

    pub fn root(&self) -> &gtk::Box {
        &self.0.root
    }

    /// One press, one folder: what takes the place of the row that left is not pressed by the same key, held, nor by the
    /// second press of two that come together. (Of the pointer, the windows see to it.)
    fn watch_keys(&self) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let held = Rc::<Cell<bool>>::default();
        let (this, down) = (Rc::downgrade(&self.0), held.clone());
        keys.connect_key_pressed(move |keys, key, _, _| {
            let Some(this) = this.upgrade().filter(|_| presses(key)) else {
                return glib::Propagation::Proceed;
            };
            let time = this.root.settings().gtk_double_click_time().max(0) as u32;
            let at = keys.current_event_time();
            if down.replace(true) || this.second_click.is_second(at, time) {
                this.second_click.refused(at);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        let up = held.clone();
        keys.connect_key_released(move |_, key, _, _| {
            if presses(key) {
                up.set(false);
            }
        });
        self.0.root.add_controller(keys);
        // let go somewhere else, it is not seen here
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(move |_| held.set(false));
        self.0.root.add_controller(focus);
    }

    /// The page is shown: what was said of the last change is over, and what is wrong with the list is said again.
    pub fn refresh(&self) {
        self.0.message.set_visible(false);
        self.0.unclear.set_text("");
        self.draw();
    }

    /// The rows follow the folders of the library. One that stays keeps its row, and the keyboard with it.
    fn draw(&self) {
        let inner = &self.0;
        let why = self.not_understood().unwrap_or_default();
        if inner.unclear.text() != why {
            inner.unclear.set_text(&why);
            announce(&inner.root, &why);
        }
        inner.unclear.set_visible(!why.is_empty());
        let folders = inner.biblioteca.shown_folders();
        inner.none.set_visible(folders.is_empty());
        let same = {
            let rows = inner.rows.borrow();
            rows.len() == folders.len()
                && rows
                    .iter()
                    .zip(&folders)
                    .all(|(row, folder)| row.path == folder.path)
        };
        if !same {
            self.rebuild(&folders);
        }
        // with a list that is not known, each would only fail
        let known = !matches!(
            inner.biblioteca.folders(),
            Err(SaveError::Unreadable | SaveError::Write(_))
        );
        inner.known.set(known);
        inner.add.set_sensitive(known && !inner.choosing.get());
        for (row, folder) in inner.rows.borrow().iter().zip(&folders) {
            row.remove.set_sensitive(known);
            let about = about(folder);
            if row.about.text() != about {
                row.about.set_text(&about);
                row.remove
                    .update_property(&[gtk::accessible::Property::Description(&about)]);
            }
        }
    }

    /// What to say of a list that is not known, or not all of it.
    fn not_understood(&self) -> Option<String> {
        let biblioteca = &self.0.biblioteca;
        let what = match biblioteca.folders() {
            Ok((_, true)) | Err(SaveError::NoFolder) => return None,
            Err(SaveError::Unreadable) => gettext(
                "O Onda não entendeu a lista de pastas no arquivo {}. Suas músicas continuam na biblioteca. Corrija o arquivo e abra o Onda de novo.",
            ),
            Ok((_, false)) => gettext(
                "O Onda não entendeu uma parte da lista de pastas no arquivo {}. As outras pastas são lidas. Até o arquivo ser corrigido, nenhuma música sai da biblioteca. Corrija o arquivo e abra o Onda de novo.",
            ),
            Err(SaveError::Write(_)) => gettext(
                "O Onda não conseguiu ler o arquivo {}. Ele pode estar em um disco desconectado. Suas músicas continuam na biblioteca. Quando o arquivo estiver disponível, abra o Onda de novo.",
            ),
        };
        Some(fill(what, &[&biblioteca.settings_file()?.display().to_string()]))
    }

    fn rebuild(&self, folders: &[Shown]) {
        let inner = &self.0;
        let before = inner.rows.take();
        let held = before.iter().position(|row| row.remove.is_focus());
        let rows: Vec<Line> = folders.iter().map(|folder| self.line(&folder.path)).collect();
        for row in &rows {
            inner.card.append(&row.root);
        }
        if let Some(at) = held {
            // the same folder; or, when it is the one that left, the one that took its place
            let same = rows.iter().find(|row| row.path == before[at].path);
            let near = same.or_else(|| rows.get(at)).or_else(|| rows.last());
            near.map_or(&inner.add, |row| &row.remove).grab_focus();
        }
        for row in &before {
            inner.card.remove(&row.root);
        }
        *inner.rows.borrow_mut() = rows;
    }

    fn line(&self, path: &Path) -> Line {
        let name = name_of(path);
        let root = gtk::Box::builder()
            .spacing(16)
            .accessible_role(gtk::AccessibleRole::ListItem)
            .build();
        root.add_css_class("linha-config");
        let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        texts.set_hexpand(true);
        texts.set_valign(gtk::Align::Center);
        let about = label("", "linha-nota");
        texts.append(&label(&name, "linha-titulo"));
        texts.append(&about);
        let remove = button(&gettext("Retirar"));
        remove.add_css_class("pilula");
        remove.set_valign(gtk::Align::Center);
        let does = fill(gettext("Retirar “{}” da biblioteca"), &[&name]);
        remove.set_tooltip_text(Some(&does));
        remove.update_property(&[gtk::accessible::Property::Label(&does)]);
        root.append(&texts);
        root.append(&remove);
        let (this, folder) = (Rc::downgrade(&self.0), path.to_owned());
        remove.connect_clicked(move |_| {
            if let Some(this) = this.upgrade().map(Self) {
                this.remove(folder.clone());
            }
        });
        Line {
            path: path.to_owned(),
            root,
            about,
            remove,
        }
    }

    /// Asks for a folder in the chooser, and puts it in the library.
    fn choose(&self) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title(&gettext("Adicionar pasta"));
        let window = self.0.root.root().and_downcast::<gtk::Window>();
        let this = self.clone();
        // one at a time
        let held = self.0.add.is_focus();
        self.0.choosing.set(true);
        self.0.add.set_sensitive(false);
        dialog.select_folder(window.as_ref(), None::<&gio::Cancellable>, move |result| {
            this.0.choosing.set(false);
            this.0.add.set_sensitive(this.0.known.get());
            if held {
                this.0.add.grab_focus();
            }
            this.chosen(result);
        });
    }

    /// What the chooser answered: a closed one changes nothing, and one that could not be shown says so.
    pub fn chosen(&self, result: Result<gio::File, glib::Error>) {
        self.0.second_click.closes();
        match result {
            Ok(file) => {
                let mut files = Intake::from_files([file]);
                match files.paths.pop() {
                    Some(folder) => self.add(folder),
                    None => self.say(&files.said(), false),
                }
            }
            Err(error) if is_dismissed(&error) => {}
            Err(_) => self.say(&gettext("A caixa de escolher pastas não abriu."), false),
        }
    }

    fn add(&self, folder: PathBuf) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let name = name_of(&folder);
            match this.0.biblioteca.add_folder(folder).await {
                Ok(()) => this.say(&fill(gettext("“{}” entrou na biblioteca."), &[&name]), true),
                Err(NotAdded::Refused(Refusal::WholeHome)) => this.say(&whole_home(), false),
                Err(NotAdded::Refused(Refusal::Within(other))) => this.say(
                    &fill(
                        gettext("“{}” já é lida com a pasta “{}”."),
                        &[&name, &name_of(&other)],
                    ),
                    false,
                ),
                Err(NotAdded::Save(error)) => this.say(&not_saved(error), false),
            }
        });
    }

    fn remove(&self, folder: PathBuf) {
        // the row below comes to where the press was
        self.0.second_click.changes();
        let this = self.clone();
        glib::spawn_future_local(async move {
            let name = name_of(&folder);
            let said = match this.0.biblioteca.remove_folder(folder).await {
                Ok(None) => fill(
                    gettext("“{}” saiu da biblioteca. Nenhum arquivo foi apagado."),
                    &[&name],
                ),
                Ok(Some(other)) => fill(
                    gettext("“{}” saiu da lista, mas continua sendo lida com a pasta “{}”."),
                    &[&name, &name_of(&other)],
                ),
                Err(error) => return this.say(&not_saved(error), false),
            };
            if let Some(why) = this.not_understood() {
                // its songs stay for now, and what is said of the list says so
                this.0.message.set_visible(false);
                announce(&this.0.root, &why);
                return bring_into_sight(&this.0.unclear);
            }
            this.say(&said, true);
        });
    }

    /// `well`: it was done, and nothing is wrong.
    fn say(&self, text: &str, well: bool) {
        let message = &self.0.message;
        if well {
            message.add_css_class("calma");
        } else {
            message.remove_css_class("calma");
        }
        message.set_text(text);
        message.set_visible(true);
        announce(&self.0.root, text);
        bring_into_sight(message);
    }
}

/// Whether this key presses the button that has the keyboard.
fn presses(key: gdk::Key) -> bool {
    use gdk::Key;
    matches!(
        key,
        Key::Return | Key::KP_Enter | Key::ISO_Enter | Key::space | Key::KP_Space
    )
}

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        // a path has no spaces to break at
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .build();
    label.add_css_class(class);
    label
}

/// The name of a folder; all of its path, when it ends in none.
fn name_of(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.to_string_lossy().into_owned()
}

/// The second line of a row: where the folder is, and how many files of it are in the library, or why it is not read.
fn about(folder: &Shown) -> String {
    let what = match folder.why {
        None => fill(
            ngettext("{} arquivo", "{} arquivos", folder.files as u32),
            &[&folder.files.to_string()],
        ),
        Some(NoFolder::Missing) => gettext("Não encontrada agora. Se está num disco, conecte-o."),
        Some(NoFolder::Unreadable) => gettext("O Onda não conseguiu ler esta pasta."),
        Some(NoFolder::DoesNotAnswer) => gettext("O disco desta pasta não respondeu."),
        Some(NoFolder::WholeHome) => whole_home(),
    };
    format!("{} · {what}", folder.path.display())
}

fn whole_home() -> String {
    gettext("O Onda não lê a pasta pessoal inteira. Escolha uma pasta dentro dela.")
}

/// Once it has its place, which it has on the next frame.
fn bring_into_sight(message: &gtk::Label) {
    let placed = Cell::new(false);
    message.add_tick_callback(move |message, _| {
        if !placed.replace(true) {
            return glib::ControlFlow::Continue;
        }
        let page = message.ancestor(gtk::Viewport::static_type());
        if let Some(page) = page.and_downcast::<gtk::Viewport>() {
            page.scroll_to(message, None);
        }
        glib::ControlFlow::Break
    });
}
