//! The Fila page: what is queued, what plays now, the buttons to open files and folders, and the
//! messages (what was left out, what does not play).

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
};

use gtk::{gdk, prelude::*};
use gtk4 as gtk;

use crate::{
    cover, failure,
    i18n::{clock, fill, gettext, ngettext},
    player::{Player, State},
    track::Track,
};

#[derive(Clone)]
pub struct FilaPage {
    pub root: gtk::Box,
    pub open_files: gtk::Button,
    pub open_folder: gtk::Button,
    pub clear: gtk::Button,
    pub empty_open_files: gtk::Button,
    pub empty_open_folder: gtk::Button,
    summary: gtk::Label,
    list: gtk::ListBox,
    pages: gtk::Stack,
    notice: gtk::Box,
    notice_text: gtk::Label,
    dirty: Rc<Cell<bool>>,
    player: Player,
    last: Rc<RefCell<Vec<Track>>>,
    /// The covers in the rows: the songs of an album share one picture, which goes with the last row that has it.
    covers: Rc<RefCell<HashMap<PathBuf, glib::WeakRef<gdk::Texture>>>>,
    /// Whether the music plays, for the bars of the track that sings.
    playing: Rc<Cell<bool>>,
    /// At the top of the page, large: the track that plays now.
    spotlit: Spotlit,
}

/// The track that plays, at the top of the Fila: its cover and its name in the large title of KoemaOS.
#[derive(Clone)]
struct Spotlit {
    root: gtk::Box,
    cover: gtk::Image,
    title: gtk::Label,
    artist: gtk::Label,
    album: gtk::Label,
}

impl Spotlit {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 24);
        root.add_css_class("destaque");
        let cover = gtk::Image::new();
        cover.set_pixel_size(144);
        cover.set_overflow(gtk::Overflow::Hidden);
        cover.add_css_class("destaque-capa");
        let words = gtk::Box::new(gtk::Orientation::Vertical, 2);
        words.set_valign(gtk::Align::Center);
        let label = |class: &str| {
            let label = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            label.add_css_class(class);
            words.append(&label);
            label
        };
        let title = label("destaque-titulo");
        let artist = label("destaque-artista");
        let album = label("destaque-album");
        root.append(&cover);
        root.append(&words);
        root.set_visible(false);
        Self {
            root,
            cover,
            title,
            artist,
            album,
        }
    }

    fn show(&self, track: Option<&Track>) {
        self.root.set_visible(track.is_some());
        let Some(track) = track else { return };
        if self.title.text() != track.title && self.root.is_mapped() {
            super::agora::come_in(&[self.root.upcast_ref()]);
        }
        match &track.cover {
            Some(path) => self.cover.set_from_file(Some(path)),
            None => self.cover.set_icon_name(Some(if track.video {
                "video-x-generic-symbolic"
            } else {
                "audio-x-generic-symbolic"
            })),
        }
        self.title.set_text(&track.title);
        self.artist.set_text(&track.artist);
        self.album.set_text(&track.album);
        self.album.set_visible(!track.album.is_empty());
    }
}

fn button(text: &str) -> gtk::Button {
    gtk::Button::with_label(text)
}

impl FilaPage {
    pub fn new(player: &Player) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 16);
        root.add_css_class("page");
        let spotlit = Spotlit::new();
        root.append(&spotlit.root);

        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let titles = gtk::Box::new(gtk::Orientation::Vertical, 4);
        titles.set_hexpand(true);
        let title = gtk::Label::builder().label(gettext("Fila")).xalign(0.0).build();
        title.add_css_class("fila-titulo");
        let summary = gtk::Label::builder().xalign(0.0).build();
        summary.add_css_class("page-about");
        titles.append(&title);
        titles.append(&summary);
        let open_files = button(&gettext("Abrir arquivos…"));
        open_files.add_css_class("pilula-acento");
        let open_folder = button(&gettext("Abrir pasta…"));
        let clear = button(&gettext("Limpar"));
        for b in [&open_folder, &clear] {
            b.add_css_class("pilula");
        }
        // the buttons sit at the right of the title, and under it when the page is narrow
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_valign(gtk::Align::Start);
        for b in [&open_files, &open_folder, &clear] {
            buttons.append(b);
        }
        head.append(&titles);
        head.append(&buttons);
        {
            let head = head.clone();
            let buttons = buttons.clone();
            super::watch_size(&root, move |page| {
                let narrow = page.width() > 0 && page.width() < 560;
                let orientation = if narrow {
                    gtk::Orientation::Vertical
                } else {
                    gtk::Orientation::Horizontal
                };
                if head.orientation() != orientation {
                    head.set_orientation(orientation);
                    buttons.set_halign(if narrow {
                        gtk::Align::Start
                    } else {
                        gtk::Align::End
                    });
                }
            });
        }
        head.set_valign(gtk::Align::Start);
        root.append(&head);

        // a message: what was left out, what does not play
        let notice = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        notice.add_css_class("mensagem");
        notice.set_visible(false);
        let notice_text = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .hexpand(true)
            .selectable(false)
            .build();
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.set_valign(gtk::Align::Start);
        let name = gettext("Fechar a mensagem");
        close.set_tooltip_text(Some(&name));
        close.update_property(&[gtk::accessible::Property::Label(&name)]);
        notice.append(&notice_text);
        notice.append(&close);
        notice.set_accessible_role(gtk::AccessibleRole::Alert);
        root.append(&notice);
        let hide = notice.clone();
        close.connect_clicked(move |_| hide.set_visible(false));

        let pages = gtk::Stack::new();
        pages.set_vexpand(true);

        // nothing queued yet
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 12);
        empty.set_valign(gtk::Align::Center);
        empty.set_halign(gtk::Align::Center);
        // the Biá, the sabiá of KoemaOS, waving: something to sing is all she waits for
        let icon = gtk::Image::from_icon_name(super::BIA_ICON);
        icon.set_pixel_size(160);
        icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        let status = gtk::Label::new(Some(&gettext("A Fila está vazia")));
        status.add_css_class("status-title");
        let hint = gtk::Label::new(Some(&gettext(
            "Abra arquivos de música ou uma pasta, ou solte-os aqui.",
        )));
        hint.add_css_class("page-about");
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_halign(gtk::Align::Center);
        let empty_open_files = button(&gettext("Abrir arquivos…"));
        empty_open_files.add_css_class("pilula-acento");
        let empty_open_folder = button(&gettext("Abrir pasta…"));
        empty_open_folder.add_css_class("pilula");
        buttons.append(&empty_open_files);
        buttons.append(&empty_open_folder);
        for w in [
            icon.upcast_ref::<gtk::Widget>(),
            status.upcast_ref(),
            hint.upcast_ref(),
            buttons.upcast_ref(),
        ] {
            empty.append(w);
        }
        pages.add_named(&empty, Some("vazia"));

        let list = gtk::ListBox::new();
        list.add_css_class("faixa-lista");
        list.set_selection_mode(gtk::SelectionMode::None);
        list.set_activate_on_single_click(false);
        // Tab leaves the Fila in one step, as it leaves any list, and Shift+Tab too: the arrows move
        // between its tracks. Without this, a long Fila stands between the keyboard and the bar.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let edges = list.clone();
        keys.connect_key_pressed(move |_, key, _, state| {
            let back = key == gdk::Key::ISO_Left_Tab
                || (key == gdk::Key::Tab && state.contains(gdk::ModifierType::SHIFT_MASK));
            if back {
                if let Some(first) = edges.row_at_index(0) {
                    first.grab_focus();
                }
            } else if key == gdk::Key::Tab {
                let mut last = 0;
                while edges.row_at_index(last + 1).is_some() {
                    last += 1;
                }
                if let Some(row) = edges.row_at_index(last) {
                    row.grab_focus();
                }
            }
            // the window's own Tab then moves on from the edge of the list
            glib::Propagation::Proceed
        });
        list.add_controller(keys);
        let card = gtk::ScrolledWindow::new();
        card.set_child(Some(&super::spotlight::over(&list)));
        card.set_vexpand(true);
        card.set_hscrollbar_policy(gtk::PolicyType::Never);
        card.update_property(&[gtk::accessible::Property::Label(&gettext("Fila"))]);
        pages.add_named(&card, Some("lista"));
        root.append(&pages);

        let page = Self {
            root,
            open_files,
            open_folder,
            clear,
            empty_open_files,
            empty_open_folder,
            summary,
            list,
            pages,
            notice,
            notice_text,
            dirty: Rc::default(),
            player: player.clone(),
            last: Rc::default(),
            covers: Rc::default(),
            playing: Rc::default(),
            spotlit,
        };
        let p = player.clone();
        page.list
            .connect_row_activated(move |_, row| p.play_index(row.index() as usize));
        let p = player.clone();
        page.clear.connect_clicked(move |_| p.clear());
        page.refresh();
        // a change is drawn at most four times a second, however many tracks say theirs at once
        let this = page.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            if this.dirty.replace(false) {
                this.refresh();
            }
            glib::ControlFlow::Continue
        });
        page
    }

    pub fn mark_changed(&self) {
        self.dirty.set(true);
    }

    pub fn say(&self, text: &str) {
        self.say_with_detail(text, "");
    }

    /// Says `text`, with the technical sentence behind it kept for whoever wants it: in the hint of the
    /// message and in its description for the screen reader.
    pub fn say_with_detail(&self, text: &str, detail: &str) {
        self.notice_text.set_text(text);
        self.notice.set_visible(!text.is_empty());
        let detail = (!detail.is_empty()).then(|| fill(gettext("Detalhe técnico: {}"), &[detail]));
        self.notice.set_tooltip_text(detail.as_deref());
        self.notice
            .update_property(&[gtk::accessible::Property::Description(
                detail.as_deref().unwrap_or(""),
            )]);
    }

    pub fn notice_text(&self) -> String {
        self.notice_text.text().to_string()
    }

    /// Draws the list again from the player's Fila.
    // shortcut: a row is made for every track, which is slow for tens of thousands of them; a list model with recycled rows is the way when the library comes
    pub fn refresh(&self) {
        let tracks = self.player.tracks();
        let current = self.player.current();
        self.spotlit.show(current.and_then(|at| tracks.get(at)));
        if *self.last.borrow() == tracks
            && !self.dirty.get()
            && self.list.first_child().is_some() == !tracks.is_empty()
        {
            // which one plays is part of the names
            self.name_things();
            return;
        }
        self.pages
            .set_visible_child_name(if tracks.is_empty() { "vazia" } else { "lista" });
        self.clear.set_sensitive(!tracks.is_empty());
        let known: u64 = tracks.iter().filter_map(|t| t.duration).sum();
        // less than a minute is said as one
        let minutes = (known / 60_000_000_000).max(u64::from(known > 0));
        self.summary.set_text(&if tracks.is_empty() {
            String::new()
        } else {
            let count = tracks.len().to_string();
            let tracks_text = fill(ngettext("{} faixa", "{} faixas", tracks.len() as u32), &[&count]);
            fill(gettext("{} · {} min"), &[&tracks_text, &minutes.to_string()])
        });
        // only the rows of the tracks that changed are made again
        let last = self.last.take();
        for (at, track) in tracks.iter().enumerate() {
            let old = self.list.row_at_index(at as i32);
            if old.is_some() && last.get(at) == Some(track) {
                continue;
            }
            if let Some(old) = old {
                self.list.remove(&old);
            }
            let cover = track.cover.as_ref().and_then(|path| self.cover(path));
            self.list.insert(&row(at, track, cover, &self.playing), at as i32);
        }
        while let Some(gone) = self.list.row_at_index(tracks.len() as i32) {
            self.list.remove(&gone);
        }
        *self.last.borrow_mut() = tracks;
        self.name_things();
    }

    /// The cover at `path`, small, as the rows show it.
    fn cover(&self, path: &Path) -> Option<gdk::Texture> {
        let mut covers = self.covers.borrow_mut();
        if let Some(cover) = covers.get(path).and_then(glib::WeakRef::upgrade) {
            return Some(cover);
        }
        let cover = gdk::Texture::from_filename(cover::small(path))
            .or_else(|_| gdk::Texture::from_filename(path))
            .ok()?;
        covers.retain(|_, cover| cover.upgrade().is_some());
        covers.insert(path.to_owned(), cover.downgrade());
        Some(cover)
    }

    /// Names the list and its rows for the screen reader: the list says how many tracks the Fila holds
    /// and which one plays, each row says its place, its title and whether it plays or does not. The row
    /// that plays, or waits in a pause, is marked too; when nothing plays, none is.
    pub fn name_things(&self) {
        let tracks = self.player.tracks();
        let current = self.player.current();
        let state = self.player.state();
        if self.playing.replace(state == State::Playing) != (state == State::Playing) {
            self.wake_the_bars();
        }
        self.mark_current(current.filter(|_| state != State::Stopped));
        let list_name = if tracks.is_empty() {
            gettext("Fila vazia.")
        } else {
            let count = tracks.len().to_string();
            let mut text = fill(
                gettext("Fila, {}."),
                &[&fill(
                    ngettext("{} faixa", "{} faixas", tracks.len() as u32),
                    &[&count],
                )],
            );
            if let Some((at, track)) = current.and_then(|at| Some((at, tracks.get(at)?)))
                && state != State::Stopped
            {
                text += " ";
                text += &fill(
                    match state {
                        State::Playing => gettext("Tocando agora: faixa {}, {}."),
                        _ => gettext("Em pausa: faixa {}, {}."),
                    },
                    &[&(at + 1).to_string(), &track.title],
                );
            }
            text
        };
        self.list
            .update_property(&[gtk::accessible::Property::Label(&list_name)]);
        let mut at = 0;
        let mut child = self.list.first_child();
        while let Some(row) = child {
            if let Some(track) = tracks.get(at) {
                let status = match (Some(at) == current, state) {
                    (true, State::Playing) => Some(gettext("tocando agora")),
                    (true, State::Paused) => Some(gettext("em pausa")),
                    _ => None,
                };
                row.update_property(&[gtk::accessible::Property::Label(&row_name(at, track, status))]);
            }
            at += 1;
            child = row.next_sibling();
        }
    }

    fn mark_current(&self, current: Option<usize>) {
        let mut at = 0;
        let mut child = self.list.first_child();
        while let Some(row) = child {
            if let Some(content) = row.downcast_ref::<gtk::ListBoxRow>().and_then(|r| r.child()) {
                mark(&content, Some(at) == current);
            }
            at += 1;
            child = row.next_sibling();
        }
    }

    /// The bars of the track that sings are drawn again: they start moving, or stand still.
    fn wake_the_bars(&self) {
        let mut child = self.list.first_child();
        while let Some(row) = child {
            if let Some(slot) = place_of(&row) {
                if let Some(bars) = slot.child_by_name("cantando") {
                    bars.queue_draw();
                }
            }
            child = row.next_sibling();
        }
    }
}

/// The place at the start of a row: its number, or the bars when it sings.
fn place_of(row: &gtk::Widget) -> Option<gtk::Stack> {
    row.downcast_ref::<gtk::ListBoxRow>()?
        .child()?
        .first_child()?
        .downcast()
        .ok()
}

fn mark(line: &gtk::Widget, current: bool) {
    if current {
        line.add_css_class("faixa-atual");
    } else {
        line.remove_css_class("faixa-atual");
    }
    if let Some(slot) = line.first_child().and_then(|w| w.downcast::<gtk::Stack>().ok()) {
        slot.set_visible_child_name(if current { "cantando" } else { "numero" });
    }
}

fn row(at: usize, track: &Track, cover: Option<gdk::Texture>, playing: &Rc<Cell<bool>>) -> gtk::ListBoxRow {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    line.add_css_class("faixa");
    if track.problem.is_some() || track.refusal.is_some() {
        line.add_css_class("faixa-recusada");
    }
    let number = gtk::Label::new(Some(&(at + 1).to_string()));
    number.set_width_chars(3);
    number.add_css_class("faixa-info");
    let slot = gtk::Stack::new();
    slot.add_named(&number, Some("numero"));
    slot.add_named(&super::singing::bars(playing.clone()), Some("cantando"));
    line.append(&slot);
    // the cover, small; a video, or a track without one, says what it is
    let cover = match &cover {
        Some(cover) => gtk::Image::from_paintable(Some(cover)),
        None => gtk::Image::from_icon_name(if track.video {
            "video-x-generic-symbolic"
        } else {
            "audio-x-generic-symbolic"
        }),
    };
    cover.set_pixel_size(40);
    cover.set_overflow(gtk::Overflow::Hidden);
    cover.add_css_class("faixa-capa");
    cover.set_accessible_role(gtk::AccessibleRole::Presentation);
    line.append(&cover);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 0);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    let title = gtk::Label::builder()
        .label(&track.title)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    title.add_css_class("faixa-titulo");
    texts.append(&title);
    let why = failure::of(track);
    let info = match (&why, &track.refusal) {
        (Some(why), _) => fill(gettext("Não toca: {}"), &[&why.short()]),
        (None, Some(reason)) => fill(gettext("Não toca no modo exclusivo: {}"), &[reason]),
        (None, None) if track.video && track.artist.is_empty() => track.format.clone(),
        (None, None) => track.artist.clone(),
    };
    let artist = gtk::Label::builder()
        .label(&info)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    artist.add_css_class(if track.problem.is_some() || track.refusal.is_some() {
        "aviso-faixa"
    } else {
        "faixa-info"
    });
    texts.append(&artist);
    line.append(&texts);
    let album = gtk::Label::builder()
        .label(&track.album)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(24)
        .build();
    album.add_css_class("faixa-info");
    album.set_visible(!track.album.is_empty());
    line.append(&album);
    let duration = gtk::Label::new(Some(&track.duration.map(clock).unwrap_or_default()));
    duration.add_css_class("faixa-info");
    duration.set_width_chars(5);
    duration.set_xalign(1.0);
    line.append(&duration);
    // what the row shows is already in its name: the screen reader is not told it again, piece by piece
    for shown in [
        number.upcast_ref::<gtk::Widget>(),
        title.upcast_ref(),
        artist.upcast_ref(),
        album.upcast_ref(),
        duration.upcast_ref(),
    ] {
        // a role and not the hidden state, which the toolkit sets back each time a widget is shown
        shown.set_accessible_role(gtk::AccessibleRole::Presentation);
    }
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&line));
    // the line is cut when the window is narrow: the whole sentence is in the hint, and after it the technical
    // one, for whoever wants it. On the row, and not on its line of 15 pixels, which the pointer misses
    let technical = track.problem.as_ref();
    let technical = technical.map(|technical| fill(gettext("Detalhe técnico: {}"), &[technical]));
    if technical.is_some() || track.refusal.is_some() {
        // the row's name already says why: only the technical sentence is new to the screen reader
        let new = technical.as_deref().unwrap_or("");
        row.update_property(&[gtk::accessible::Property::Description(new)]);
        let hint: Vec<&str> = std::iter::once(info.as_str())
            .chain(technical.as_deref())
            .collect();
        row.set_tooltip_text(Some(&hint.join("\n")));
    }
    row.update_property(&[gtk::accessible::Property::Label(&row_name(at, track, None))]);
    row
}

/// What a row is called for the screen reader: "3. Title Artist", then whether it plays now, then why
/// it does not play when it does not.
fn row_name(at: usize, track: &Track, status: Option<String>) -> String {
    let mut name = format!("{}. {} {}", at + 1, track.title, track.artist)
        .trim_end()
        .to_owned();
    if let Some(status) = status {
        name += &format!(", {status}");
    }
    if let Some(why) = failure::of(track) {
        name += &format!(". {}", fill(gettext("Não toca: {}"), &[&why.short()]));
    } else if let Some(reason) = &track.refusal {
        name += &format!(". {}", fill(gettext("Não toca no modo exclusivo: {}"), &[reason]));
    }
    name
}
