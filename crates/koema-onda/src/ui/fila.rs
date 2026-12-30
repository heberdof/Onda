//! The Fila page: what is queued, what plays now, the buttons to open files and folders, and the
//! messages (what was left out, what does not play).

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use gtk::{gdk, gio, prelude::*};
use gtk4 as gtk;

use crate::{
    cover,
    failure::{self, Failure},
    i18n::{clock, fill, gettext, ngettext},
    player::{Player, State},
    track::Track,
};

/// For how long no other song is found that does not play before the last one is said.
const QUIET: Duration = Duration::from_secs(1);

/// How far apart two songs that do not play are said: what it takes to say one. A folder of them would fill the screen
/// reader with sentences that wait for one another; on the screen each takes the place of the one before.
const APART: Duration = Duration::from_secs(5);

#[cfg(feature = "test-hooks")]
thread_local! {
    /// [`QUIET`] and [`APART`], for a test that does not wait for them.
    pub static PACE: Cell<(Duration, Duration)> = const { Cell::new((QUIET, APART)) };
}

/// [`QUIET`] and [`APART`].
fn pace() -> (Duration, Duration) {
    #[cfg(feature = "test-hooks")]
    return PACE.get();
    #[cfg(not(feature = "test-hooks"))]
    (QUIET, APART)
}

/// The failures of one kind, as the screen reader is told of them.
#[derive(Default)]
struct Burst {
    /// When one was last said.
    said: Cell<Option<Instant>>,
    /// Since when there is one to be said.
    since: Cell<Option<Instant>>,
    /// Says the last one, later: its words too.
    later: RefCell<Option<(glib::SourceId, String)>>,
}

impl Burst {
    /// What still was to be said, which will not be said later.
    fn hush(&self) -> Option<String> {
        self.since.take();
        let (later, words) = self.later.take()?;
        later.remove();
        Some(words)
    }
}

/// The songs that are left behind. Each kind is told of by itself: the last one is no news of the other.
#[derive(Default)]
struct Failures {
    unplayable: Burst,
    /// Those the device does not take.
    refused: Burst,
    /// The one said last, when it was not known to be skipped.
    found: Cell<Option<u64>>,
    /// Those that were told of as the Fila skipped them.
    skipped: RefCell<HashSet<u64>>,
}

impl Failures {
    fn hush(&self) {
        self.unplayable.hush();
        self.refused.hush();
    }
}

#[derive(Clone)]
pub struct FilaPage {
    pub root: gtk::Box,
    pub open_files: gtk::Button,
    pub open_folder: gtk::Button,
    pub clear: gtk::Button,
    pub empty_open_files: gtk::Button,
    pub empty_open_folder: gtk::Button,
    summary: gtk::Label,
    list: gtk::ListView,
    /// One for each track, with nothing in it: what a row shows is in `last`.
    places: gio::ListStore,
    /// Whether the current track is to be on the screen when the list is shown.
    wanted: Rc<Cell<bool>>,
    /// The rows that are made: those near the screen.
    made: Rc<RefCell<Vec<gtk::ListItem>>>,
    pages: gtk::Stack,
    notice: gtk::Box,
    notice_text: gtk::Label,
    notice_scroll: gtk::ScrolledWindow,
    /// What the last opening left out: it stays above what is said later, until the person closes the message.
    left_out: Rc<RefCell<String>>,
    /// The last thing said, and the technical sentence behind it.
    last_said: Rc<RefCell<(String, String)>>,
    failures: Rc<Failures>,
    /// Whether to say that something is still being opened.
    waiting: Rc<Cell<bool>>,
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
        match track.cover.as_deref().and_then(super::large_cover) {
            Some(cover) => self.cover.set_paintable(Some(&cover)),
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

pub(super) fn button(text: &str) -> gtk::Button {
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
        // the Fila opens empty, and a drawing that finds nothing new does not say so
        clear.set_sensitive(false);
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
            // a name may have nowhere to break it
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .hexpand(true)
            .selectable(false)
            .build();
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.set_valign(gtk::Align::Start);
        let name = gettext("Fechar a mensagem");
        close.set_tooltip_text(Some(&name));
        close.update_property(&[gtk::accessible::Property::Label(&name)]);
        let notice_scroll = scrolled_past_eight_lines(&notice_text);
        notice.append(&notice_scroll);
        notice.append(&close);
        notice.set_accessible_role(gtk::AccessibleRole::Alert);
        root.append(&notice);
        let left_out = Rc::<RefCell<String>>::default();
        let last_said = Rc::<RefCell<(String, String)>>::default();
        let waiting = Rc::<Cell<bool>>::default();
        let failures = Rc::<Failures>::default();
        let (hide, told, last, still, later) = (
            notice.clone(),
            left_out.clone(),
            last_said.clone(),
            waiting.clone(),
            failures.clone(),
        );
        close.connect_clicked(move |_| {
            hide.set_visible(false);
            later.hush();
            told.take();
            last.take();
            still.set(false);
        });

        let pages = gtk::Stack::new();
        pages.set_vexpand(true);
        // the list does not keep the height of the empty page: on a low screen it gives it to the message
        pages.set_vhomogeneous(false);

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

        // only the rows near the screen are made, however long the Fila is
        let places = gio::ListStore::new::<glib::Object>();
        let factory = gtk::SignalListItemFactory::new();
        let list = gtk::ListView::new(
            Some(gtk::NoSelection::new(Some(places.clone()))),
            Some(factory.clone()),
        );
        list.add_css_class("faixa-lista");
        // Tab leaves the Fila in one step, as it leaves any list, and Shift+Tab too: the arrows move
        // between its tracks. Without this, a long Fila stands between the keyboard and the bar.
        list.set_tab_behavior(gtk::ListTabBehavior::Item);
        let card = gtk::ScrolledWindow::new();
        card.set_child(Some(&list));
        card.set_vexpand(true);
        card.set_hscrollbar_policy(gtk::PolicyType::Never);
        card.update_property(&[gtk::accessible::Property::Label(&gettext("Fila"))]);
        pages.add_named(&super::spotlight::over(&card, &list), Some("lista"));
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
            places,
            wanted: Rc::default(),
            made: Rc::default(),
            pages,
            notice,
            notice_text,
            notice_scroll,
            left_out,
            last_said,
            failures,
            waiting,
            dirty: Rc::default(),
            player: player.clone(),
            last: Rc::default(),
            covers: Rc::default(),
            playing: Rc::default(),
            spotlit,
        };
        let this = page.clone();
        factory.connect_bind(move |_, item| {
            let item: &gtk::ListItem = item.downcast_ref().expect("the rows of a list");
            this.made.borrow_mut().push(item.clone());
            this.draw(item);
        });
        let made = page.made.clone();
        factory.connect_unbind(move |_, item| {
            made.borrow_mut().retain(|other| other != item);
            let item: &gtk::ListItem = item.downcast_ref().expect("the rows of a list");
            item.set_child(None::<&gtk::Widget>);
        });
        let this = page.clone();
        page.list.connect_map(move |list| {
            let this = this.clone();
            list.add_tick_callback(move |_, _| {
                this.go_to_the_wanted();
                glib::ControlFlow::Break
            });
        });
        let p = player.clone();
        page.list.connect_activate(move |_, at| p.choose(at as usize));
        // the space key plays a track as Enter does, where the toolkit would have it select the row
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (p, made, list) = (player.clone(), page.made.clone(), page.list.clone());
        keys.connect_key_pressed(move |_, key, _, state| {
            let held = gtk::accelerator_get_default_mod_mask();
            if key != gdk::Key::space || state.intersects(held) {
                return glib::Propagation::Proceed;
            }
            let line = list.focus_child().and_then(|row| row.first_child());
            let at = made
                .borrow()
                .iter()
                .find(|item| item.child() == line)
                .map(|item| item.position());
            let Some(at) = at else {
                return glib::Propagation::Proceed;
            };
            p.choose(at as usize);
            glib::Propagation::Stop
        });
        page.list.add_controller(keys);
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

    /// Has the row of the current track on the screen, and the keyboard starts from it: the Fila is another one.
    pub fn bring(&self) {
        self.wanted.set(true);
        if self.list.is_mapped() {
            self.go_to_the_wanted();
        }
    }

    /// The toolkit takes a list to another row when it is not shown, or before its first frame: it waits for that.
    fn go_to_the_wanted(&self) {
        // (the current one of now: another may have begun since it was asked for)
        let at = self.player.current().unwrap_or(0) as u32;
        if self.wanted.take() && at < self.places.n_items() {
            self.list.scroll_to(at, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    /// How many rows it keeps an eye on.
    #[cfg(feature = "test-hooks")]
    pub fn rows_made(&self) -> usize {
        self.made.borrow().len()
    }

    pub fn mark_changed(&self) {
        self.dirty.set(true);
    }

    /// Says what an opening left out, if anything, in the place of all that was said.
    pub fn say_left_out(&self, text: &str) {
        self.left_out.replace(text.to_owned());
        self.say("");
        super::announce(&self.root, text);
        // read from its beginning; what comes or goes later leaves the person where they are
        self.notice_scroll.vadjustment().set_value(0.0);
    }

    /// Says it after what another opening left out, and leaves the person where they are reading.
    pub fn say_left_out_too(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut said = self.left_out.borrow().clone();
        if said.is_empty() {
            return self.say_left_out(text);
        }
        if text.contains(&came_unplayed()) {
            // said once, of the last one
            said = without_unplayed(&said);
        }
        self.left_out
            .replace(format!("{said}\n{text}").trim_start().to_owned());
        self.say("");
        super::announce(&self.root, text);
    }

    /// Says, or stops saying, that something is still being opened.
    pub fn show_waiting(&self, waiting: bool) {
        if self.waiting.replace(waiting) != waiting {
            self.draw_notice();
            if waiting {
                super::announce(&self.root, &still_opening());
            }
        }
    }

    /// A song plays, or the Fila is empty: that it did not play is over.
    pub fn forget_unplayed(&self) {
        let said = self.left_out.borrow().clone();
        let rest = without_unplayed(&said);
        if rest != said {
            self.left_out.replace(rest);
            self.draw_notice();
        }
    }

    /// `text` is no longer true: it goes, unless something else was said after it.
    pub fn forget(&self, text: &str) {
        if self.last_said.borrow().0 == text {
            self.say("");
        }
    }

    pub fn say(&self, text: &str) {
        self.say_with_detail(text, "");
    }

    /// Says `text`, with the technical sentence behind it kept for whoever wants it: in the hint of the
    /// message and in its description for the screen reader.
    pub fn say_with_detail(&self, text: &str, detail: &str) {
        self.failures.unplayable.hush();
        // it leaves the screen now: who hears it is not to lose it
        if let Some(refused) = self.failures.refused.hush() {
            self.failures.refused.said.set(Some(Instant::now()));
            super::announce(&self.root, &refused);
        }
        self.put(text, detail);
        super::announce(&self.root, text);
    }

    /// Says that a file was found not to play.
    pub fn say_unplayable(&self, id: u64, text: &str, detail: &str) {
        // said already, with more
        if !self.failures.skipped.borrow().contains(&id) {
            self.put(text, detail);
            self.announce_failure(text, false, pace().0, Some(id));
        }
    }

    /// Says that the Fila goes on to the next song, as this one does not play.
    pub fn say_skipped(&self, id: u64, text: &str, detail: &str) {
        self.say_left_behind(id, text, detail, false);
    }

    /// Says that the Fila goes on to the next song, as the device does not take this one.
    pub fn say_refused(&self, id: u64, text: &str) {
        self.say_left_behind(id, text, "", true);
    }

    fn say_left_behind(&self, id: u64, text: &str, detail: &str, refused: bool) {
        let failures = &self.failures;
        failures.skipped.borrow_mut().insert(id);
        self.put(text, detail);
        let said = failures.unplayable.said.get();
        if said.is_some_and(|at| at.elapsed() < pace().1) && failures.found.get() == Some(id) {
            // what waits to be said is no longer the last
            failures.unplayable.hush();
        } else {
            self.announce_failure(text, refused, Duration::ZERO, None);
        }
    }

    /// Has the last failure of its kind announced: after `quiet` with no other, or after [`APART`] when they do not end,
    /// and [`APART`] from the one before.
    fn announce_failure(&self, text: &str, refused: bool, quiet: Duration, found: Option<u64>) {
        fn burst(failures: &Failures, refused: bool) -> &Burst {
            if refused {
                &failures.refused
            } else {
                &failures.unplayable
            }
        }
        let its = burst(&self.failures, refused);
        let since = its.since.get().unwrap_or_else(Instant::now);
        its.hush();
        its.since.set(Some(since));
        let left = |at: Instant| pace().1.saturating_sub(at.elapsed());
        let wait = quiet
            .min(left(since))
            .max(its.said.get().map_or(Duration::ZERO, left));
        let (failures, words, root) = (self.failures.clone(), text.to_owned(), self.root.downgrade());
        let say = move || {
            let its = burst(&failures, refused);
            its.later.take();
            its.since.take();
            its.said.set(Some(Instant::now()));
            if !refused {
                failures.found.set(found);
            }
            if let Some(root) = root.upgrade() {
                super::announce(&root, &words);
            }
        };
        if wait.is_zero() {
            return say();
        }
        its.later
            .replace(Some((glib::timeout_add_local_once(wait, say), text.to_owned())));
    }

    /// Shows it in the place of the last thing said.
    fn put(&self, text: &str, detail: &str) {
        self.last_said.replace((text.to_owned(), detail.to_owned()));
        self.draw_notice();
    }

    fn draw_notice(&self) {
        let (text, detail) = self.last_said.borrow().clone();
        let mut said = self.left_out.borrow().clone();
        let waiting = if self.waiting.get() {
            still_opening()
        } else {
            String::new()
        };
        for text in [text, waiting] {
            if !said.is_empty() && !text.is_empty() {
                said.push('\n');
            }
            said += &text;
        }
        self.notice_text.set_text(&said);
        self.notice.set_visible(!said.is_empty());
        let detail = (!detail.is_empty()).then(|| fill(gettext("Detalhe técnico: {}"), &[&detail]));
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
    pub fn refresh(&self) {
        let tracks = self.player.tracks();
        let current = self.player.current();
        self.spotlit.show(current.and_then(|at| tracks.get(at)));
        if *self.last.borrow() == tracks
            && !self.dirty.get()
            && self.places.n_items() as usize == tracks.len()
        {
            // which one plays is part of the names
            self.name_things();
            return;
        }
        self.pages
            .set_visible_child_name(if tracks.is_empty() { "vazia" } else { "lista" });
        self.clear.set_sensitive(!tracks.is_empty());
        let known: u64 = tracks.iter().filter_map(|t| t.duration).sum();
        self.summary.set_text(&count_and_length(tracks.len(), known));
        // only the rows of the tracks that changed are made again
        let count = tracks.len() as u32;
        let last = self.last.replace(tracks);
        for item in &*self.made.borrow() {
            let at = item.position() as usize;
            if self.last.borrow().get(at) != last.get(at) {
                self.draw(item);
            }
        }
        // the rows that come and go change `made`
        let had = self.places.n_items();
        let new: Vec<glib::Object> = (had..count).map(|_| glib::Object::new()).collect();
        self.places
            .splice(had.min(count), had.saturating_sub(count), &new);
        self.name_things();
    }

    /// Puts its track in a row.
    fn draw(&self, item: &gtk::ListItem) {
        let at = item.position() as usize;
        let tracks = self.last.borrow();
        let Some(track) = tracks.get(at) else { return };
        // the cover of a song of the library is looked for when its row is near the screen
        self.player.read_soon(track);
        let cover = track.cover.as_ref().and_then(|path| self.cover(path));
        let line = line(at, track, cover, &self.playing);
        // the line is cut when the window is narrow: the whole sentence is in the hint, and after it the technical
        // one, for whoever wants it. On all of it, and not on its line of 15 pixels, which the pointer misses
        let technical = track.problem.as_ref();
        let technical = technical.map(|technical| fill(gettext("Detalhe técnico: {}"), &[technical]));
        let hint = (technical.is_some() || track.refusal.is_some() || track.cut).then(|| {
            let sentences: Vec<_> = std::iter::once(info(track)).chain(technical.clone()).collect();
            sentences.join("\n")
        });
        line.set_tooltip_text(hint.as_deref());
        super::not_to_be_selected(&line);
        item.set_child(Some(&line));
        // the row's name already says why: only the technical sentence is new to the screen reader
        item.set_accessible_description(&technical.unwrap_or_default());
        self.name(item, track);
    }

    /// Names a row for the screen reader, and marks the one of the track that plays.
    fn name(&self, item: &gtk::ListItem, track: &Track) {
        let (at, state) = (item.position() as usize, self.player.state());
        let current = self.player.current() == Some(at);
        let status = match (current, state) {
            (true, State::Playing) => Some(gettext("tocando agora")),
            (true, State::Paused) => Some(gettext("em pausa")),
            _ => None,
        };
        item.set_accessible_label(&row_name(at, track, status));
        if let Some(line) = item.child() {
            mark(&line, current && state != State::Stopped);
        }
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
        let count = self.player.len();
        let state = self.player.state();
        if self.playing.replace(state == State::Playing) != (state == State::Playing) {
            self.wake_the_bars();
        }
        let list_name = if count == 0 {
            gettext("Fila vazia.")
        } else {
            let tracks = fill(
                ngettext("{} faixa", "{} faixas", count as u32),
                &[&count.to_string()],
            );
            let mut text = fill(gettext("Fila, {}."), &[&tracks]);
            if let Some((at, track)) = self.player.current().zip(self.player.current_track())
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
        for item in &*self.made.borrow() {
            // the Fila may have changed, and its rows not yet
            if let Some(track) = self.last.borrow().get(item.position() as usize) {
                self.name(item, track);
            }
        }
    }

    /// The bars of the track that sings are drawn again: they start moving, or stand still.
    fn wake_the_bars(&self) {
        for item in &*self.made.borrow() {
            let slot = item.child().and_then(|line| place_of(&line));
            if let Some(bars) = slot.and_then(|slot| slot.child_by_name("cantando")) {
                bars.queue_draw();
            }
        }
    }
}

/// The place at the start of a row: its number, or the bars when it sings.
fn place_of(line: &gtk::Widget) -> Option<gtk::Stack> {
    line.first_child()?.downcast().ok()
}

fn mark(line: &gtk::Widget, current: bool) {
    if current {
        line.add_css_class("faixa-atual");
    } else {
        line.remove_css_class("faixa-atual");
    }
    if let Some(slot) = place_of(line) {
        slot.set_visible_child_name(if current { "cantando" } else { "numero" });
    }
}

fn not_there() -> String {
    gettext("Não encontrada agora. Se está num disco, conecte-o.")
}

/// The second line of a row: whose the track is, or why it does not play, or that not all of it is there.
fn info(track: &Track) -> String {
    match (failure::of(track), &track.refusal) {
        (Some(Failure::Missing), _) => not_there(),
        (Some(why), _) => fill(gettext("Não toca: {}"), &[&why.short()]),
        (None, Some(reason)) => fill(gettext("Não toca no modo exclusivo: {}"), &[reason]),
        (None, None) if track.cut => Failure::Damaged.sentence(),
        (None, None) if track.video && track.artist.is_empty() => track.format.clone(),
        (None, None) => track.artist.clone(),
    }
}

/// What is in the row of a track.
fn line(at: usize, track: &Track, cover: Option<gdk::Texture>, playing: &Rc<Cell<bool>>) -> gtk::Box {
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
    let second = if track.problem.is_some() || track.refusal.is_some() || track.cut {
        "aviso-faixa"
    } else {
        "faixa-info"
    };
    texts(
        &line,
        &track.title,
        &info(track),
        second,
        &track.album,
        track.duration,
    );
    // a role and not the hidden state, which the toolkit sets back each time a widget is shown
    number.set_accessible_role(gtk::AccessibleRole::Presentation);
    line
}

/// What a row says of a track, at its end: the title over the line `second`, of this class, then the album and the length.
/// What it shows is in the name of the row: the screen reader is not told it again, piece by piece.
pub(super) fn texts(
    line: &gtk::Box,
    title: &str,
    second: &str,
    class: &str,
    album: &str,
    duration: Option<u64>,
) {
    let text = |text: &str, class: &str| {
        let text = gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            // a role and not the hidden state, which the toolkit sets back each time a widget is shown
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        text.add_css_class(class);
        text
    };
    let both = gtk::Box::new(gtk::Orientation::Vertical, 0);
    both.set_hexpand(true);
    both.set_valign(gtk::Align::Center);
    both.append(&text(title, "faixa-titulo"));
    both.append(&text(second, class));
    line.append(&both);
    let of = text(album, "faixa-info");
    of.set_max_width_chars(24);
    of.set_visible(!album.is_empty());
    line.append(&of);
    let length = gtk::Label::new(Some(&duration.map(clock).unwrap_or_default()));
    length.set_accessible_role(gtk::AccessibleRole::Presentation);
    length.add_css_class("faixa-info");
    length.set_width_chars(5);
    length.set_xalign(1.0);
    line.append(&length);
}

/// How many tracks a list has and how many minutes they take; nothing for an empty one.
pub(super) fn count_and_length(tracks: usize, known: u64) -> String {
    if tracks == 0 {
        return String::new();
    }
    // less than a minute is said as one
    let minutes = (known / 60_000_000_000).max(u64::from(known > 0));
    let count = fill(
        ngettext("{} faixa", "{} faixas", tracks as u32),
        &[&tracks.to_string()],
    );
    fill(gettext("{} · {} min"), &[&count, &minutes.to_string()])
}

/// What a row is called for the screen reader: "3. Title Artist", then whether it plays now, then why
/// it does not play when it does not, or that its file is cut.
fn row_name(at: usize, track: &Track, status: Option<String>) -> String {
    let mut name = format!("{}. {} {}", at + 1, track.title, track.artist)
        .trim_end()
        .to_owned();
    if let Some(status) = status {
        name += &format!(", {status}");
    }
    if let Some(Failure::Missing) = failure::of(track) {
        name += &format!(". {}", not_there());
    } else if let Some(why) = failure::of(track) {
        name += &format!(". {}", fill(gettext("Não toca: {}"), &[&why.short()]));
    } else if let Some(reason) = &track.refusal {
        name += &format!(". {}", fill(gettext("Não toca no modo exclusivo: {}"), &[reason]));
    } else if track.cut {
        name += &format!(". {}", Failure::Damaged.sentence());
    }
    name
}

/// `text` in a view as high as it is, up to eight lines: past them the window would not fit a low screen, and it
/// scrolls. The keyboard stops at it only then, and there a screen reader is told all of the text, seen or not.
fn scrolled_past_eight_lines(text: &gtk::Label) -> gtk::ScrolledWindow {
    let scroll = gtk::ScrolledWindow::builder()
        .accessible_role(gtk::AccessibleRole::Group)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        // the bar stays in sight: it tells that there is more
        .overlay_scrolling(false)
        // not only `focusable`: the view would keep the Tab key to itself, with the focus elsewhere
        .can_focus(false)
        .hexpand(true)
        .child(text)
        .build();
    let fit = {
        let (scroll, text) = (scroll.downgrade(), text.downgrade());
        move || {
            let (Some(scroll), Some(text)) = (scroll.upgrade(), text.upgrade()) else {
                return;
            };
            let most = text
                .create_pango_layout(Some(&["X"; 8].join("\n")))
                .pixel_size()
                .1;
            // never shown yet, it has no width to be measured in
            let whole = match text.width() {
                0 => 0,
                width => text.measure(gtk::Orientation::Vertical, width).1,
            };
            let least = whole.min(most);
            if (scroll.max_content_height(), scroll.min_content_height()) != (most, least) {
                scroll.set_min_content_height(-1);
                scroll.set_max_content_height(most);
                scroll.set_min_content_height(least);
            }
            let scrolls = whole > most;
            // it stops being a stop of the keyboard: whoever is at it goes on to the X
            if !scrolls
                && scroll.has_focus()
                && let Some(close) = scroll.next_sibling()
            {
                close.grab_focus();
            }
            scroll.set_can_focus(scrolls);
            if scrolls {
                scroll.update_property(&[gtk::accessible::Property::Label(&text.text())]);
            } else {
                scroll.reset_property(gtk::AccessibleProperty::Label);
            }
        }
    };
    // the size changes with the words, and with the width and the size of the text, told in the middle of a layout
    let words = fit.clone();
    text.connect_label_notify(move |_| words());
    scroll.vadjustment().connect_changed(move |_| {
        glib::idle_add_local_once(fit.clone());
    });
    // the page keys, Home and End are the view's own
    let keys = gtk::EventControllerKey::new();
    let held = gtk::accelerator_get_default_mod_mask();
    let adjustment = scroll.vadjustment();
    keys.connect_key_pressed(move |_, key, _, state| {
        let step = match key {
            // with a key held it is another command; Caps Lock is in the state too, and holds nothing
            _ if state.intersects(held) => return glib::Propagation::Proceed,
            gdk::Key::Up => -adjustment.step_increment(),
            gdk::Key::Down => adjustment.step_increment(),
            _ => return glib::Propagation::Proceed,
        };
        adjustment.set_value(adjustment.value() + step);
        glib::Propagation::Stop
    });
    scroll.add_controller(keys);
    scroll
}

fn still_opening() -> String {
    gettext("Ainda abrindo o que você pediu…")
}

/// What says that something came too late to play by itself.
pub fn came_unplayed() -> String {
    gettext("O que você pediu demorou a abrir e entrou no fim da Fila, sem tocar.")
}

fn without_unplayed(said: &str) -> String {
    let unplayed = came_unplayed();
    let rest: Vec<_> = said.lines().filter(|line| *line != unplayed).collect();
    rest.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_of_the_row_of_a_cut_song_says_it_after_the_artist() {
        let track = Track {
            title: "Um".into(),
            artist: "Ana".into(),
            cut: true,
            ..Track::from_path(Path::new("/music/a.wav"))
        };
        let said = "O arquivo está danificado ou incompleto.";
        assert_eq!(row_name(0, &track, None), format!("1. Um Ana. {said}"));
        assert_eq!(info(&track), said);
    }

    #[test]
    fn a_row_says_the_first_of_what_there_is_to_say() {
        let mut track = Track {
            title: "Um".into(),
            artist: "Ana".into(),
            ..Track::from_path(Path::new("/music/a.wav"))
        };
        // from the last to be said to the first, each with all the ones before it
        let said = |track: &Track, second: &str, more: &str| {
            assert_eq!(info(track), second);
            assert_eq!(row_name(0, track, None), format!("1. Um Ana{more}"));
        };
        said(&track, "Ana", "");
        track.cut = true;
        let words = "O arquivo está danificado ou incompleto.";
        said(&track, words, &format!(". {words}"));
        track.refusal = Some("96 kHz".into());
        let words = "Não toca no modo exclusivo: 96 kHz";
        said(&track, words, &format!(". {words}"));
        track.problem = Some("gone".into());
        track.failure = Some(Failure::Unreadable);
        let words = "Não toca: não foi possível ler o arquivo";
        said(&track, words, &format!(". {words}"));
        track.failure = Some(Failure::Missing);
        let words = "Não encontrada agora. Se está num disco, conecte-o.";
        said(&track, words, &format!(". {words}"));
    }
}
