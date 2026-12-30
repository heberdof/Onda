//! The page "Biblioteca": the songs of the library, which come as the folders are read. The library is another
//! thread's, and its songs are put in order on one more: the window only takes what changed in the list.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
    time::{Duration, Instant},
};

use gtk::{gdk, gio, prelude::*};
use gtk4 as gtk;

use super::{
    albuns::{Albuns, SIDE},
    announce,
    fila::{button, count_and_length, texts},
};
use crate::{
    config::{self, Folders, SaveError},
    folders::{self, Refusal, Shown},
    i18n::{clock, fill, gettext, ngettext},
    indexer::{Indexer, NoFolder, Report},
    library::{Kept, Problem},
    shelf::{self, Album, AlbumId, Changes, Order, Row},
    track::Track,
};

/// How often the page looks at what the library has to say.
const LOOKS: Duration = Duration::from_millis(250);

/// How long the library may take to open (another Onda may be at it) before the page says that it did not.
const PATIENCE: Duration = Duration::from_secs(30);

#[cfg(feature = "test-hooks")]
thread_local! {
    /// [`PATIENCE`], for a test that does not wait for it.
    pub static OPENS_WITHIN: Cell<Duration> = const { Cell::new(PATIENCE) };
}

/// [`PATIENCE`].
fn patience() -> Duration {
    #[cfg(feature = "test-hooks")]
    return OPENS_WITHIN.get();
    #[cfg(not(feature = "test-hooks"))]
    PATIENCE
}

/// What an indexer is started with.
type Start = dyn Fn() -> Indexer;

type Grant = dyn Fn(Wish);

/// What the songs of the library became, from the thread that put them in order.
struct Shelved {
    /// What the list shows: every song, or those of the album that is open.
    rows: Vec<Arc<Row>>,
    changes: Option<Changes>,
    albums: Vec<Arc<Album>>,
    cards: Option<Changes>,
    /// How many songs there are, and how long they take.
    all: (usize, u64),
}

/// What of the library is on the page.
#[derive(Clone, Default, PartialEq, Eq)]
enum View {
    #[default]
    Songs,
    Albums,
    Album(AlbumId),
}

/// What the page asks of the window: the Fila changes with it in sight, and it goes to the track that plays.
pub enum Wish {
    /// These tracks take the place of the Fila, from this one on.
    Play(Vec<Track>, usize),
    Append(Box<Track>),
    Undo,
}

/// Why a folder did not come to the library.
#[derive(Debug)]
pub enum NotAdded {
    Refused(Refusal),
    Save(SaveError),
}

/// Why no folder was read.
enum Nothing {
    /// The folder of music of the system is this one, the whole home of the person.
    WholeHome(PathBuf),
    NoFolder,
    AllRefused,
}

#[derive(Clone)]
pub struct Biblioteca(Rc<Inner>);

struct Inner {
    root: gtk::Box,
    /// The title of the page, and under it the choice between the songs and the albums.
    head: gtk::Box,
    choice: gtk::Box,
    by_songs: gtk::ToggleButton,
    by_albums: gtk::ToggleButton,
    /// In their place when an album is open: the way back, its cover, its names and the button that plays it.
    album_head: gtk::Box,
    back: gtk::Button,
    album_cover: gtk::Box,
    album_title: gtk::Label,
    album_artist: gtk::Label,
    album_summary: gtk::Label,
    play_album: gtk::Button,
    albuns: Albuns,
    summary: gtk::Label,
    sort: gtk::MenuButton,
    /// Whose state is the order: the menu marks it.
    sorting: gio::SimpleAction,
    pages: gtk::Stack,
    status: gtk::Label,
    hint: gtk::Label,
    open_files: gtk::Button,
    open_folder: gtk::Button,
    again: gtk::Button,
    list: gtk::ListView,
    /// One for each row, with the row in it: a row that stays keeps its own whatever comes before it.
    places: gio::ListStore,
    /// The rows that are made: the ones near the screen.
    made: RefCell<Vec<gtk::ListItem>>,
    /// Said when the reading stopped with songs in the list, and the way to begin it again.
    stopped: gtk::Box,
    stopped_text: gtk::Label,
    go_on: gtk::Button,
    notice: gtk::Box,
    notice_text: gtk::Label,
    undo: gtk::Button,
    menu: gtk::PopoverMenu,
    /// Of the song that the menu is about.
    pointed: RefCell<Option<Arc<Row>>>,
    songs: RefCell<Arc<Vec<Arc<Kept>>>>,
    /// All that the library has, with the videos.
    kept: RefCell<Vec<Arc<Kept>>>,
    /// The folders that the last reading that ended could not look at: they are told while another goes on.
    refused: RefCell<Vec<(PathBuf, NoFolder)>>,
    /// Called when the folders, or what is known of them, may have changed.
    folders_changed: RefCell<Option<Rc<dyn Fn()>>>,
    rows: RefCell<Vec<Arc<Row>>>,
    albums: RefCell<Vec<Arc<Album>>>,
    view: RefCell<View>,
    /// How many songs the library has, and how long they take.
    all: Cell<(usize, u64)>,
    order: Cell<Order>,
    /// The order the rows and the albums are in, and the album that the rows are of.
    ordered: RefCell<(Order, Option<AlbumId>)>,
    /// How many times the rows were changed with no waiting: what was being put in order then is of no use.
    turns: Cell<u64>,
    /// Whether the songs are being put in order, and whether that is to be done again.
    working: Cell<bool>,
    stale: Cell<bool>,
    /// What the library said of its folders and of itself, the last time.
    report: RefCell<Option<Report>>,
    /// Whether the end of the first search was said.
    said: Cell<bool>,
    wish: RefCell<Option<Rc<Grant>>>,
    start: RefCell<Option<Rc<Start>>>,
    /// The folder of music, once the library is to be read: the system may have none.
    music: RefCell<Option<Option<PathBuf>>>,
    indexer: RefCell<Option<Indexer>>,
    /// Since when it waits for the library to open.
    since: Cell<Option<Instant>>,
    home: RefCell<Option<PathBuf>>,
}

fn label(class: &str) -> gtk::Label {
    let label = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .max_width_chars(56)
        .build();
    label.add_css_class(class);
    label
}

fn name_of(order: Order) -> String {
    match order {
        Order::Title => gettext("título"),
        Order::Artist => gettext("artista"),
        Order::Album => gettext("álbum"),
        Order::Added => gettext("adicionadas há pouco"),
    }
}

fn count(rows: usize) -> String {
    fill(
        ngettext("{} faixa", "{} faixas", rows as u32),
        &[&rows.to_string()],
    )
}

pub(super) fn out_of_reach() -> String {
    gettext("O arquivo não está ao alcance agora. Se está num disco, conecte-o.")
}

/// What an album is called for the screen reader.
pub(super) fn album_name(album: &Album) -> String {
    let songs = count(album.rows.len());
    let away = if album.away() {
        gettext("indisponível")
    } else {
        String::new()
    };
    in_a_row(&[&album.name, &album.artist, &songs, &away])
}

/// What is said, one after the other.
fn in_a_row(parts: &[&str]) -> String {
    let parts: Vec<&str> = parts.iter().copied().filter(|part| !part.is_empty()).collect();
    parts.join(", ")
}

/// What is in the row of a song, in the list of all or in the one of its `album`.
fn line(row: &Row, album: Option<&Album>) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    line.add_css_class("faixa");
    let song = row.song();
    if let Some(album) = album {
        let number = gtk::Label::new(Some(&album.number(row)));
        number.set_width_chars(4);
        number.add_css_class("faixa-info");
        number.set_accessible_role(gtk::AccessibleRole::Presentation);
        line.append(&number);
    }
    texts(
        &line,
        &row.title,
        &song.artist,
        "faixa-info",
        if album.is_some() { "" } else { &song.album },
        song.duration,
    );
    if song.away {
        line.add_css_class("faixa-ausente");
        line.set_tooltip_text(Some(&out_of_reach()));
    }
    line
}

/// What a row is called for the screen reader.
fn row_name(row: &Row, album: Option<&Album>) -> String {
    let song = row.song();
    let length = song.duration.map(clock).unwrap_or_default();
    let away = if song.away {
        gettext("indisponível")
    } else {
        String::new()
    };
    match album {
        Some(album) => in_a_row(&[&album.number(row), &row.title, &song.artist, &length, &away]),
        None => in_a_row(&[&row.title, &song.artist, &song.album, &length, &away]),
    }
}

fn row_of(item: &gtk::ListItem) -> Option<Arc<Row>> {
    let held = item.item().and_downcast::<glib::BoxedAnyObject>()?;
    let row = held.borrow::<Arc<Row>>().clone();
    Some(row)
}

fn held(row: &Arc<Row>) -> glib::Object {
    glib::BoxedAnyObject::new(row.clone()).upcast()
}

impl Default for Biblioteca {
    fn default() -> Self {
        Self::new()
    }
}

impl Biblioteca {
    pub(super) fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 16);
        root.add_css_class("page");
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        head.set_valign(gtk::Align::Start);
        let titles = gtk::Box::new(gtk::Orientation::Vertical, 4);
        titles.set_hexpand(true);
        let title = gtk::Label::builder()
            .label(gettext("Biblioteca"))
            .xalign(0.0)
            .build();
        title.add_css_class("fila-titulo");
        let summary = gtk::Label::builder().xalign(0.0).build();
        summary.add_css_class("page-about");
        titles.append(&title);
        titles.append(&summary);
        let sort = gtk::MenuButton::new();
        // the button is inside it
        if let Some(inside) = sort.first_child() {
            inside.add_css_class("pilula");
        }
        sort.set_valign(gtk::Align::Start);
        sort.set_visible(false);
        let orders = gio::Menu::new();
        for order in Order::ALL {
            let item = gio::MenuItem::new(Some(&name_of(order)), None);
            item.set_action_and_target_value(Some("biblioteca.ordenar"), Some(&order.word().to_variant()));
            orders.append_item(&item);
        }
        sort.set_menu_model(Some(&orders));
        head.append(&titles);
        head.append(&sort);
        root.append(&head);
        let choice = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        choice.set_visible(false);
        let [by_albums, by_songs] = [gettext("Álbuns"), gettext("Faixas")].map(|name| {
            let one = gtk::ToggleButton::with_label(&name);
            one.add_css_class("pilula");
            choice.append(&one);
            one
        });
        by_albums.set_group(Some(&by_songs));
        by_songs.set_active(true);
        root.append(&choice);

        let album_head = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        album_head.set_visible(false);
        let back = gtk::Button::from_icon_name("go-previous-symbolic");
        back.add_css_class("flat");
        back.set_valign(gtk::Align::Start);
        let name = gettext("Voltar");
        back.set_tooltip_text(Some(&name));
        back.update_property(&[gtk::accessible::Property::Label(&name)]);
        let album_cover = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let names = gtk::Box::new(gtk::Orientation::Vertical, 4);
        names.set_valign(gtk::Align::Center);
        names.set_hexpand(true);
        let [album_title, album_artist, album_summary] =
            ["fila-titulo", "faixa-titulo", "page-about"].map(|class| {
                let label = gtk::Label::builder()
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build();
                label.add_css_class(class);
                names.append(&label);
                label
            });
        let play_album = button(&gettext("Tocar"));
        play_album.add_css_class("pilula-acento");
        play_album.set_halign(gtk::Align::Start);
        play_album.set_margin_top(8);
        names.append(&play_album);
        for part in [
            back.upcast_ref::<gtk::Widget>(),
            album_cover.upcast_ref(),
            names.upcast_ref(),
        ] {
            album_head.append(part);
        }
        root.append(&album_head);

        let pages = gtk::Stack::new();
        pages.set_vexpand(true);
        pages.set_vhomogeneous(false);
        // no song to show: what is going on, or what went wrong, and what can be done
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 12);
        empty.set_valign(gtk::Align::Center);
        empty.set_halign(gtk::Align::Center);
        let icon = gtk::Image::from_icon_name(super::BIA_ICON);
        icon.set_pixel_size(160);
        icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        let (status, hint) = (label("status-title"), label("page-about"));
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_halign(gtk::Align::Center);
        let again = button(&gettext("Tentar de novo"));
        let open_files = button(&gettext("Abrir arquivos…"));
        let open_folder = button(&gettext("Abrir pasta…"));
        open_files.add_css_class("pilula-acento");
        for other in [&open_folder, &again] {
            other.add_css_class("pilula");
        }
        for one in [&open_files, &open_folder, &again] {
            buttons.append(one);
        }
        empty.append(&icon);
        empty.append(&status);
        empty.append(&hint);
        empty.append(&buttons);
        pages.add_named(&empty, Some("vazia"));

        // only the rows near the screen are made, however long the library is
        let places = gio::ListStore::new::<glib::Object>();
        let factory = gtk::SignalListItemFactory::new();
        let list = gtk::ListView::new(
            Some(gtk::NoSelection::new(Some(places.clone()))),
            Some(factory.clone()),
        );
        list.add_css_class("faixa-lista");
        list.add_css_class("biblioteca");
        list.set_tab_behavior(gtk::ListTabBehavior::Item);
        let card = gtk::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        card.update_property(&[gtk::accessible::Property::Label(&gettext("Biblioteca"))]);
        pages.add_named(&super::spotlight::over(&card, &list), Some("lista"));
        // the cards; and what is there when no song names its album
        let opener = Rc::new(RefCell::new(Weak::<Inner>::new()));
        let page = opener.clone();
        let albuns = Albuns::new(move |album| {
            if let Some(inner) = page.borrow().upgrade() {
                Self(inner).open_album(&album);
            }
        });
        pages.add_named(&albuns.root, Some("albuns"));
        let none = gtk::Box::new(gtk::Orientation::Vertical, 12);
        none.set_valign(gtk::Align::Center);
        for (class, words) in [
            ("status-title", gettext("Nenhum álbum")),
            (
                "page-about",
                gettext("As músicas sem nome de álbum ficam em Faixas."),
            ),
        ] {
            let label = label(class);
            label.set_text(&words);
            none.append(&label);
        }
        pages.add_named(&none, Some("sem-albuns"));
        root.append(&pages);

        // each is told once, when it comes: one does not take the place of the other
        let (stopped, stopped_text, go_on) = message(&gettext("Tentar de novo"));
        root.append(&stopped);
        // what was done, and the way back
        let (notice, notice_text, undo) = message(&gettext("Desfazer"));
        root.append(&notice);

        let choices = gio::Menu::new();
        choices.append(Some(&gettext("Tocar")), Some("biblioteca.tocar"));
        choices.append(Some(&gettext("Adicionar à Fila")), Some("biblioteca.adicionar"));
        let menu = gtk::PopoverMenu::from_model(Some(&choices));
        menu.set_has_arrow(false);
        menu.set_halign(gtk::Align::Start);
        menu.set_parent(&list);

        let first = Order::default().word().to_variant();
        let sorting = gio::SimpleAction::new_stateful("ordenar", Some(glib::VariantTy::STRING), &first);
        let page = Self(Rc::new(Inner {
            root,
            head,
            choice,
            by_songs,
            by_albums,
            album_head,
            back,
            album_cover,
            album_title,
            album_artist,
            album_summary,
            play_album,
            albuns,
            summary,
            sort,
            sorting,
            pages,
            status,
            hint,
            open_files,
            open_folder,
            again,
            list,
            places,
            made: RefCell::default(),
            stopped,
            stopped_text,
            go_on,
            notice,
            notice_text,
            undo,
            menu,
            pointed: RefCell::default(),
            songs: RefCell::default(),
            kept: RefCell::default(),
            refused: RefCell::default(),
            rows: RefCell::default(),
            albums: RefCell::default(),
            view: RefCell::default(),
            all: Cell::default(),
            order: Cell::default(),
            ordered: RefCell::default(),
            turns: Cell::default(),
            working: Cell::default(),
            stale: Cell::default(),
            report: RefCell::default(),
            said: Cell::default(),
            wish: RefCell::default(),
            start: RefCell::default(),
            folders_changed: RefCell::default(),
            music: RefCell::default(),
            indexer: RefCell::default(),
            since: Cell::default(),
            home: RefCell::default(),
        }));
        *opener.borrow_mut() = Rc::downgrade(&page.0);
        page.wire(&factory);
        page.name_the_order();
        page.settle();
        page
    }

    fn wire(&self, factory: &gtk::SignalListItemFactory) {
        let inner = &self.0;
        let on = |act: fn(&Self)| {
            let page = Rc::downgrade(&self.0);
            move || {
                if let Some(inner) = Weak::upgrade(&page) {
                    act(&Self(inner));
                }
            }
        };
        let page = Rc::downgrade(inner);
        factory.connect_bind(move |_, item| {
            let item: &gtk::ListItem = item.downcast_ref().expect("the rows of a list");
            if let Some(inner) = page.upgrade() {
                inner.made.borrow_mut().push(item.clone());
                draw(item, Self(inner).album().as_deref());
            }
        });
        let page = Rc::downgrade(inner);
        factory.connect_unbind(move |_, item| {
            let item: &gtk::ListItem = item.downcast_ref().expect("the rows of a list");
            if let Some(inner) = page.upgrade() {
                inner.made.borrow_mut().retain(|other| other != item);
            }
            item.set_child(None::<&gtk::Widget>);
        });
        let page = Rc::downgrade(inner);
        inner.list.connect_activate(move |_, at| {
            if let Some(inner) = page.upgrade() {
                Self(inner).play(at as usize);
            }
        });

        // the space plays as Enter does; with Ctrl, Enter adds to the end of the Fila; the menu has a key of its own
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let page = Rc::downgrade(inner);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(page) = page.upgrade().map(Self) else {
                return glib::Propagation::Proceed;
            };
            let held = state & gtk::accelerator_get_default_mod_mask();
            let (none, control) = (gdk::ModifierType::empty(), gdk::ModifierType::CONTROL_MASK);
            let Some(item) = page.under_the_keyboard() else {
                return glib::Propagation::Proceed;
            };
            match key {
                gdk::Key::space if held == none => page.play(item.position() as usize),
                gdk::Key::Return | gdk::Key::KP_Enter if held == control => page.append(row_of(&item)),
                gdk::Key::Menu => page.open_menu(&item, None),
                gdk::Key::F10 if held == gdk::ModifierType::SHIFT_MASK => page.open_menu(&item, None),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        inner.list.add_controller(keys);
        let second = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let page = Rc::downgrade(inner);
        second.connect_pressed(move |_, _, x, y| {
            let page = page.upgrade().map(Self);
            if let Some((page, item)) = page.and_then(|page| page.at(x, y).map(|item| (page, item))) {
                page.open_menu(&item, Some((x, y)));
            }
        });
        inner.list.add_controller(second);

        let actions = gio::SimpleActionGroup::new();
        let action = |name: &str, act: fn(&Self)| {
            let action = gio::SimpleAction::new(name, None);
            let act = on(act);
            action.connect_activate(move |_, _| act());
            actions.add_action(&action);
        };
        action("tocar", |page| {
            if let Some(at) = page.pointed() {
                page.play(at);
            }
        });
        action("adicionar", |page| {
            let row = page
                .pointed()
                .and_then(|at| page.0.rows.borrow().get(at).cloned());
            page.append(row);
        });
        let page = Rc::downgrade(inner);
        inner.sorting.connect_activate(move |_, word| {
            let order = word.and_then(|word| Order::of(word.str()?));
            if let Some((inner, order)) = page.upgrade().zip(order) {
                Self(inner).sort_by(order);
            }
        });
        actions.add_action(&inner.sorting);
        inner.root.insert_action_group("biblioteca", Some(&actions));

        let act = on(|page| {
            page.0.list.grab_focus();
            page.wish(Wish::Undo);
        });
        inner.undo.connect_clicked(move |_| act());
        let act = on(Self::begin);
        inner.again.connect_clicked(move |_| act());
        let act = on(|page| page.look_at(View::Songs));
        inner.by_songs.connect_clicked(move |_| act());
        let act = on(|page| page.look_at(View::Albums));
        inner.by_albums.connect_clicked(move |_| act());
        let act = on(|page| page.leave_album(page.has_the_keyboard()));
        inner.back.connect_clicked(move |_| act());
        let act = on(|page| {
            let first = page.0.rows.borrow().iter().position(|row| !row.song().away);
            if let Some(first) = first {
                page.play(first);
            }
        });
        inner.play_album.connect_clicked(move |_| act());
        // out of an album by the keys that go back elsewhere
        let keys = gtk::EventControllerKey::new();
        let page = Rc::downgrade(inner);
        keys.connect_key_pressed(move |_, key, _, state| {
            let held = state & gtk::accelerator_get_default_mod_mask();
            let back = (key == gdk::Key::Escape && held.is_empty())
                || (key == gdk::Key::Left && held == gdk::ModifierType::ALT_MASK);
            match page.upgrade().map(Self) {
                Some(page) if back && page.album().is_some() => page.leave_album(true),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        inner.root.add_controller(keys);
        let act = on(|page| {
            page.0.list.grab_focus();
            page.begin();
        });
        inner.go_on.connect_clicked(move |_| act());
        let menu = inner.menu.clone();
        inner.list.connect_destroy(move |_| menu.unparent());
    }

    pub fn root(&self) -> &gtk::Box {
        &self.0.root
    }

    /// The buttons of the page with no songs: they open a file and a folder.
    pub fn openers(&self) -> [&gtk::Button; 2] {
        [&self.0.open_files, &self.0.open_folder]
    }

    /// Who does what the person asks of the Fila here.
    pub fn connect_wish(&self, wish: impl Fn(Wish) + 'static) {
        *self.0.wish.borrow_mut() = Some(Rc::new(wish));
    }

    fn wish(&self, wish: Wish) {
        let to = self.0.wish.borrow().clone();
        if let Some(to) = to {
            to(wish);
        }
    }

    // the songs, the albums and one album

    /// The album that is open.
    fn album(&self) -> Option<Arc<Album>> {
        let View::Album(id) = &*self.0.view.borrow() else {
            return None;
        };
        self.0
            .albums
            .borrow()
            .iter()
            .find(|album| album.id == *id)
            .cloned()
    }

    fn look_at(&self, view: View) {
        if self.0.view.replace(view.clone()) != view {
            self.shelve();
            self.settle();
        }
    }

    /// Has the covers of the cards grow with the text. The one on the page of an album does not.
    pub(super) fn grow_covers(&self, text_scale: f64) {
        self.0.albuns.grow(text_scale);
    }

    /// Shows an album: its songs are the list on the screen, which plays as the list of all of them does.
    fn open_album(&self, album: &Arc<Album>) {
        let inner = &self.0;
        *inner.view.borrow_mut() = View::Album(album.id.clone());
        inner.ordered.borrow_mut().1 = Some(album.id.clone());
        inner.turns.set(inner.turns.get() + 1);
        self.put_rows(album.rows.clone(), None);
        if let Some(before) = inner.album_cover.first_child() {
            inner.album_cover.remove(&before);
        }
        inner.album_cover.append(&inner.albuns.covers.of(album, SIDE));
        self.settle();
        // the flag only says which row has the keyboard when the list has it
        inner.list.scroll_to(0, gtk::ListScrollFlags::FOCUS, None);
        inner.list.grab_focus();
        // the list of all the songs may have been on its way
        self.shelve();
    }

    /// Whether the keyboard is in this page, and the page on the screen.
    fn has_the_keyboard(&self) -> bool {
        self.keyboard_in(&self.0.root)
    }

    fn keyboard_in(&self, part: &impl IsA<gtk::Widget>) -> bool {
        let at = self.0.root.root().and_then(|window| window.focus());
        at.is_some_and(|at| at.is_mapped() && at.is_ancestor(part))
    }

    /// With no card left, or no song, the keyboard goes to what is on the screen instead.
    fn keyboard_with_no_cards(&self) {
        let to: &gtk::Button = match self.0.all.get().0 {
            0 => &self.0.open_files,
            _ => self.0.by_albums.upcast_ref(),
        };
        to.grab_focus();
    }

    /// `keyboard`: it was in the album, and goes to its card.
    fn leave_album(&self, keyboard: bool) {
        let View::Album(id) = self.0.view.replace(View::Albums) else {
            return;
        };
        self.settle();
        let empty = self.0.albums.borrow().is_empty();
        self.0.albuns.go_to(&id, keyboard && !empty);
        if keyboard && empty {
            self.keyboard_with_no_cards();
        }
        self.shelve();
    }

    // the list

    /// The row where the keyboard is.
    fn under_the_keyboard(&self) -> Option<gtk::ListItem> {
        self.item_of(&self.0.list.focus_child()?)
    }

    fn item_of(&self, row: &gtk::Widget) -> Option<gtk::ListItem> {
        let line = row.first_child()?;
        let made = self.0.made.borrow();
        made.iter()
            .find(|item| item.child().as_ref() == Some(&line))
            .cloned()
    }

    fn at(&self, x: f64, y: f64) -> Option<gtk::ListItem> {
        let mut row = self.0.list.pick(x, y, gtk::PickFlags::DEFAULT)?;
        while row.parent()? != self.0.list {
            row = row.parent()?;
        }
        self.item_of(&row)
    }

    /// Where the song of the menu is now: the list may have changed since the menu was opened.
    fn pointed(&self) -> Option<usize> {
        let row = self.0.pointed.take()?;
        let rows = self.0.rows.borrow();
        rows.iter().position(|other| other.kept.id == row.kept.id)
    }

    /// The menu of a row, where the pointer is or under the row.
    fn open_menu(&self, item: &gtk::ListItem, place: Option<(f64, f64)>) {
        let (Some(row), Some(line)) = (row_of(item), item.child()) else {
            return;
        };
        if row.song().away {
            return;
        }
        let Some(bounds) = line.compute_bounds(&self.0.list) else {
            return;
        };
        let (x, y) = place.unwrap_or((
            f64::from(bounds.x()) + 16.0,
            f64::from(bounds.y() + bounds.height()),
        ));
        self.0
            .menu
            .set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        *self.0.pointed.borrow_mut() = Some(row);
        self.0.menu.popup();
    }

    /// The list on the screen takes the place of the Fila, from this row on: not the songs that are out of reach.
    fn play(&self, at: usize) {
        let (tracks, first) = {
            let rows = self.0.rows.borrow();
            if rows.get(at).is_none_or(|row| row.song().away) {
                return;
            }
            let here = |rows: &[Arc<Row>]| rows.iter().filter(|row| !row.song().away).count();
            let tracks: Vec<Track> = rows
                .iter()
                .filter(|row| !row.song().away)
                .map(|row| row.track())
                .collect();
            (tracks, here(&rows[..at]))
        };
        self.wish(Wish::Play(tracks, first));
    }

    fn append(&self, row: Option<Arc<Row>>) {
        if let Some(row) = row.filter(|row| !row.song().away) {
            self.wish(Wish::Append(Box::new(row.track())));
        }
    }

    /// Says what was done to the Fila, with a way back if there is one.
    pub fn say(&self, text: &str, undo: bool) {
        self.0.notice_text.set_text(text);
        self.0.undo.set_visible(undo);
        self.0.notice.set_visible(true);
        announce(&self.0.root, text);
    }

    pub fn say_replaced(&self) {
        self.say(&gettext("A Fila foi trocada."), true);
    }

    pub fn say_added(&self, title: &str) {
        self.say(&fill(gettext("{} entrou no fim da Fila."), &[title]), false);
    }

    /// The Fila is another one by now: what was said of it is over.
    pub fn forget_what_was_said(&self) {
        self.0.notice.set_visible(false);
    }

    /// What is said now of what was done, if anything is.
    pub fn said(&self) -> Option<String> {
        let notice = &self.0.notice;
        notice.is_visible().then(|| self.0.notice_text.text().into())
    }

    // the order

    /// Where the order is kept: it is the one left there the last time.
    pub fn set_settings_home(&self, home: &Path) {
        *self.0.home.borrow_mut() = Some(home.to_owned());
        self.0.order.set(config::library_order(home));
        self.name_the_order();
        self.shelve();
    }

    pub fn sort_by(&self, order: Order) {
        self.0.order.set(order);
        if let Some(home) = &*self.0.home.borrow() {
            let _ = config::save_library_order(home, order);
        }
        self.name_the_order();
        self.shelve();
    }

    fn name_the_order(&self) {
        let order = self.0.order.get();
        self.0
            .sort
            .set_label(&fill(gettext("Ordenar: {}"), &[&name_of(order)]));
        self.0.sorting.set_state(&order.word().to_variant());
    }

    // the library

    /// Has the library opened and its folders read, for as long as the window is open. `start` does it again when the
    /// person asks. `music` is the folder of music, if the system has one.
    pub fn follow(&self, music: Option<PathBuf>, start: impl Fn() -> Indexer + 'static) {
        *self.0.music.borrow_mut() = Some(music);
        *self.0.start.borrow_mut() = Some(Rc::new(start));
        self.begin();
        let page = Rc::downgrade(&self.0);
        glib::timeout_add_local(LOOKS, move || {
            let Some(page) = page.upgrade().map(Self) else {
                return glib::ControlFlow::Break;
            };
            page.look();
            glib::ControlFlow::Continue
        });
    }

    fn begin(&self) {
        let start = self.0.start.borrow().clone();
        // the one before ends first: two would be in each other's way
        self.close();
        self.0.report.take();
        self.0.stopped.set_visible(false);
        *self.0.indexer.borrow_mut() = start.map(|start| start());
        self.0.since.set(Some(Instant::now()));
        self.settle();
        self.folders_changed();
    }

    /// Stops the reading of the folders. The program does it when it ends.
    pub fn close(&self) {
        self.0.indexer.take();
    }

    // the folders

    /// The folders of the library, as the last reading left them, and whether these are all: while something else is
    /// written among them, no song leaves with a folder. Or why the list of them is not known.
    pub fn folders(&self) -> Result<(Vec<Shown>, bool), SaveError> {
        let Folders { list, all } = folders::current(&self.settings_home()?)?;
        let (kept, refused) = (self.0.kept.borrow(), self.0.refused.borrow());
        Ok((folders::shown(list, &kept, &refused), all))
    }

    /// The same for the person to see: while the list is not understood, the ones that are read, which are the system's.
    pub fn shown_folders(&self) -> Vec<Shown> {
        self.folders().map_or_else(
            |_| {
                let (kept, refused) = (self.0.kept.borrow(), self.0.refused.borrow());
                folders::shown(folders::of_the_system(), &kept, &refused)
            },
            |(shown, _)| shown,
        )
    }

    /// The settings file, by its whole path.
    pub fn settings_file(&self) -> Option<PathBuf> {
        self.0.home.borrow().as_deref().map(config::file)
    }

    pub fn connect_folders(&self, changed: impl Fn() + 'static) {
        *self.0.folders_changed.borrow_mut() = Some(Rc::new(changed));
    }

    fn folders_changed(&self) {
        let changed = self.0.folders_changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    }

    /// Puts a folder in the library, and begins to read it.
    pub async fn add_folder(&self, folder: PathBuf) -> Result<(), NotAdded> {
        let home = self.settings_home().map_err(NotAdded::Save)?;
        let list = folders::current(&home).map_err(NotAdded::Save)?.list;
        let asked = folder.clone();
        let check = move || folders::check(&list, &asked, &glib::home_dir());
        // no answer is a check that broke: what is written then is still only a name in a list
        let checked = gio::spawn_blocking(check).await.unwrap_or(Ok(()));
        checked.map_err(NotAdded::Refused)?;
        config::add_library_folder(&home, &folders::of_the_system(), &folder).map_err(NotAdded::Save)?;
        // the reading that is going on ends
        self.begin();
        Ok(())
    }

    /// Takes a folder out of the library, and its songs with it. Gives the other one it is still read with, if any.
    pub async fn remove_folder(&self, folder: PathBuf) -> Result<Option<PathBuf>, SaveError> {
        let home = self.settings_home()?;
        let mut list = folders::current(&home)?.list;
        if !list.contains(&folder) {
            return Ok(None);
        }
        config::remove_library_folder(&home, &folders::of_the_system(), &folder)?;
        self.begin();
        list.retain(|one| *one != folder);
        let still = move || folders::read_with(&list, &folder, &glib::home_dir());
        Ok(gio::spawn_blocking(still).await.unwrap_or_default())
    }

    fn settings_home(&self) -> Result<PathBuf, SaveError> {
        self.0.home.borrow().clone().ok_or(SaveError::NoFolder)
    }

    fn look(&self) {
        let (kept, report) = match &*self.0.indexer.borrow() {
            Some(indexer) => (indexer.kept(), indexer.report()),
            None => return,
        };
        if let Some(kept) = kept {
            self.0.since.set(None);
            self.show(kept);
        }
        if let Some(report) = report {
            self.tell(report);
        } else if self
            .0
            .since
            .get()
            .is_some_and(|since| since.elapsed() >= patience())
        {
            if self.0.songs.borrow().is_empty() {
                self.settle();
            } else {
                // said once: whoever closes it does not have it back
                self.0.since.set(None);
                self.say_stopped(Some(in_one(did_not_open())));
            }
        }
    }

    /// Shows the songs of the library.
    pub fn show(&self, kept: Vec<Kept>) {
        let kept: Vec<_> = kept.into_iter().map(Arc::new).collect();
        let songs = kept.iter().filter(|kept| !kept.song.video).cloned();
        *self.0.songs.borrow_mut() = Arc::new(songs.collect());
        *self.0.kept.borrow_mut() = kept;
        self.shelve();
        self.folders_changed();
    }

    /// What the reading of the folders came to.
    pub fn tell(&self, report: Report) {
        let read = report.read;
        self.say_stopped(report.problem.as_ref().map(stopped));
        let ended = report.problem.is_none();
        self.0.refused.borrow_mut().clone_from(&report.refused);
        *self.0.report.borrow_mut() = Some(report);
        // the end of the first search is said, and only if it had something to read
        if ended && read > 0 && !self.0.said.replace(true) {
            let songs = count(self.0.songs.borrow().len());
            announce(&self.0.root, &fill(gettext("Procura terminada: {}."), &[&songs]));
        }
        self.settle();
        self.folders_changed();
    }

    /// Says that the reading stopped, or no longer says it. With no song in the list, it is the page itself that does.
    fn say_stopped(&self, why: Option<(String, bool)>) {
        let inner = &self.0;
        let why = why.filter(|_| !inner.songs.borrow().is_empty());
        let was = inner.stopped.is_visible();
        inner.stopped.set_visible(why.is_some());
        let Some((why, again)) = why else {
            return;
        };
        if !was || inner.stopped_text.text() != why {
            announce(&inner.root, &why);
        }
        inner.stopped_text.set_text(&why);
        inner.go_on.set_visible(again);
    }

    /// Puts the songs in order, away from the window, and then shows what changed.
    fn shelve(&self) {
        self.0.stale.set(true);
        if self.0.working.replace(true) {
            return;
        }
        let page = Rc::downgrade(&self.0);
        glib::MainContext::ref_thread_default().spawn_local(async move {
            while let Some(inner) = page.upgrade().filter(|inner| inner.stale.replace(false)) {
                let (songs, order, turn) =
                    (inner.songs.borrow().clone(), inner.order.get(), inner.turns.get());
                let of = match &*inner.view.borrow() {
                    View::Album(id) => Some(id.clone()),
                    _ => None,
                };
                // in another order, or of another album, everything is another list
                let had = inner.ordered.borrow().clone();
                let old = (had == (order, of.clone())).then(|| inner.rows.borrow().clone());
                let cards = (had.0 == order).then(|| inner.albums.borrow().clone());
                drop(inner);
                let album = of.clone();
                let work = move || {
                    let (all, albums) = shelf::sorted(&songs, order);
                    let known = (all.len(), shelf::length(&all));
                    let rows = match album {
                        None => all,
                        Some(id) => albums
                            .iter()
                            .find(|album| album.id == id)
                            .map_or_else(Vec::new, |album| album.rows.clone()),
                    };
                    Shelved {
                        changes: old.map(|old| shelf::changes(&old, &rows)),
                        cards: cards.map(|old| shelf::changes(&old, &albums)),
                        rows,
                        albums,
                        all: known,
                    }
                };
                let Ok(shelved) = gio::spawn_blocking(work).await else {
                    break;
                };
                let Some(inner) = page.upgrade() else { return };
                if inner.turns.get() != turn {
                    // the rows are other ones by now: it is done again
                    inner.stale.set(true);
                    continue;
                }
                *inner.ordered.borrow_mut() = (order, of);
                Self(inner).put(shelved);
            }
            if let Some(inner) = page.upgrade() {
                inner.working.set(false);
            }
        });
    }

    fn put(&self, shelved: Shelved) {
        let inner = &self.0;
        // before the row where it is goes away
        let (keyboard, on_a_card) = (self.has_the_keyboard(), self.keyboard_in(&inner.albuns.grid));
        // what is not on the screen when there are no songs
        let of_songs = on_a_card
            || self.keyboard_in(&inner.sort)
            || self.keyboard_in(&inner.choice)
            || self.keyboard_in(&inner.list);
        inner.all.set(shelved.all);
        inner.albuns.put(&shelved.albums, shelved.cards);
        *inner.albums.borrow_mut() = shelved.albums;
        self.put_rows(shelved.rows, shelved.changes);
        // the album that was open is no longer in the library
        if matches!(&*inner.view.borrow(), View::Album(_)) && self.album().is_none() {
            return self.leave_album(keyboard);
        }
        self.settle();
        if (on_a_card && inner.albums.borrow().is_empty()) || (of_songs && inner.all.get().0 == 0) {
            self.keyboard_with_no_cards();
        }
    }

    fn put_rows(&self, rows: Vec<Arc<Row>>, changes: Option<Changes>) {
        let places = &self.0.places;
        let kept = changes.is_some();
        let changes = changes.unwrap_or_else(|| Changes::all(places.n_items() as usize, rows.len()));
        for (at, gone, came) in changes.splices {
            let new: Vec<_> = rows[at..at + came].iter().map(held).collect();
            places.splice(at as u32, gone as u32, &new);
        }
        for &at in &changes.again {
            if let Some(held) = places.item(at as u32).and_downcast::<glib::BoxedAnyObject>() {
                held.replace(rows[at].clone());
            }
        }
        // a disk that goes away changes every song on it: the rows that are made are gone through once
        let album = self.album();
        // in an album, a song that comes may change what the others say: with a second disc, each says its own
        let again = |item: &&gtk::ListItem| {
            album.is_some() || changes.again.binary_search(&(item.position() as usize)).is_ok()
        };
        for item in self.0.made.borrow().iter().filter(again) {
            draw(item, album.as_deref());
        }
        *self.0.rows.borrow_mut() = rows;
        if !kept && places.n_items() > 0 {
            self.0.list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// Shows the list or, with no song in it, why.
    fn settle(&self) {
        let inner = &self.0;
        let ((songs, length), albums) = (inner.all.get(), inner.albums.borrow().len());
        let mut summary = count_and_length(songs, length);
        if albums > 0 {
            let albums = fill(
                ngettext("{} álbum", "{} álbuns", albums as u32),
                &[&albums.to_string()],
            );
            summary = format!("{albums} · {summary}");
        }
        inner.summary.set_text(&summary);
        inner.sort.set_visible(songs > 0);
        inner.choice.set_visible(songs > 0);
        let album = self.album();
        let whole = album.is_none();
        inner.head.set_visible(whole);
        inner.choice.set_visible(whole && songs > 0);
        inner.album_head.set_visible(!whole);
        let name = match &album {
            Some(album) => {
                inner.album_title.set_text(&album.name);
                inner.album_title.set_tooltip_text(Some(&album.name));
                inner.album_artist.set_text(&album.artist);
                inner.album_artist.set_visible(!album.artist.is_empty());
                inner
                    .album_summary
                    .set_text(&count_and_length(album.rows.len(), shelf::length(&album.rows)));
                inner.play_album.set_sensitive(!album.away());
                album_name(album)
            }
            None if songs == 0 => gettext("Biblioteca vazia."),
            None => fill(gettext("Biblioteca, {}."), &[&count(songs)]),
        };
        inner
            .list
            .update_property(&[gtk::accessible::Property::Label(&name)]);
        let cards = fill(
            gettext("Biblioteca, {}."),
            &[&fill(
                ngettext("{} álbum", "{} álbuns", albums as u32),
                &[&albums.to_string()],
            )],
        );
        inner
            .albuns
            .grid
            .update_property(&[gtk::accessible::Property::Label(&cards)]);
        let by_albums = *inner.view.borrow() != View::Songs;
        inner.by_albums.set_active(by_albums);
        inner.by_songs.set_active(!by_albums);
        inner.pages.set_visible_child_name(match &*inner.view.borrow() {
            _ if songs == 0 => "vazia",
            View::Albums if albums == 0 => "sem-albuns",
            View::Albums => "albuns",
            _ => "lista",
        });
        let report = inner.report.borrow();
        let late = inner
            .since
            .get()
            .is_some_and(|since| since.elapsed() >= patience());
        let (title, hint, again) = match &*report {
            None if late => did_not_open(),
            None => (gettext("Procurando suas músicas…"), String::new(), false),
            Some(report) => match (&report.problem, self.nothing_read(report)) {
                (Some(problem), _) => of_the_file(problem).unwrap_or_else(did_not_open),
                (None, Some(Nothing::WholeHome(folder))) => (
                    fill(gettext("O Onda não leu “{}”"), &[&folder.display().to_string()]),
                    gettext(
                        "O sistema diz que a sua pasta de músicas é a sua pasta pessoal inteira, e o Onda não lê tudo o que é seu. Abra suas músicas pelos botões abaixo.",
                    ),
                    false,
                ),
                (None, Some(Nothing::NoFolder)) => (
                    gettext("Sua biblioteca está vazia"),
                    gettext("Nenhuma pasta é lida agora. Adicione uma em Configurações."),
                    false,
                ),
                (None, Some(Nothing::AllRefused)) => (
                    gettext("Sua biblioteca está vazia"),
                    gettext("Abra arquivos de música ou uma pasta, ou solte-os aqui."),
                    false,
                ),
                (None, None) => (
                    gettext("Sua biblioteca está vazia"),
                    gettext(
                        "O Onda não achou músicas nas pastas da biblioteca. Adicione outra pasta em Configurações, ou abra um arquivo.",
                    ),
                    false,
                ),
            },
        };
        inner.status.set_text(&title);
        inner.hint.set_text(&hint);
        inner.hint.set_visible(!hint.is_empty());
        inner.again.set_visible(again);
    }

    /// Why there was nowhere to look for songs, if there was not.
    fn nothing_read(&self, report: &Report) -> Option<Nothing> {
        let music = self.0.music.borrow();
        let whole = report.refused.iter().find(|(folder, why)| {
            *why == NoFolder::WholeHome && music.as_ref().is_none_or(|music| music.as_ref() == Some(folder))
        });
        if let Some((folder, _)) = whole {
            return Some(Nothing::WholeHome(folder.clone()));
        }
        let folders = self.shown_folders();
        if folders.is_empty() {
            Some(Nothing::NoFolder)
        } else {
            let all = folders.iter().all(|folder| folder.why.is_some());
            all.then_some(Nothing::AllRefused)
        }
    }

    /// The title and the text of the page with no songs, while it is shown.
    pub fn empty_says(&self) -> Option<(String, String)> {
        let shown = self
            .0
            .pages
            .visible_child_name()
            .is_some_and(|name| name == "vazia");
        shown.then(|| (self.0.status.text().into(), self.0.hint.text().into()))
    }

    /// The titles in the list, in its order.
    pub fn titles(&self) -> Vec<String> {
        self.0.rows.borrow().iter().map(|row| row.title.clone()).collect()
    }
}

/// A message at the foot of the page: it, its words and the button for what it `does`. It has one that closes it.
fn message(does: &str) -> (gtk::Box, gtk::Label, gtk::Button) {
    let notice = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    notice.add_css_class("mensagem");
    notice.add_css_class("calma");
    notice.set_visible(false);
    notice.set_accessible_role(gtk::AccessibleRole::Alert);
    let words = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .hexpand(true)
        .build();
    let act = button(does);
    act.add_css_class("pilula");
    let close = gtk::Button::from_icon_name("window-close-symbolic");
    close.add_css_class("flat");
    let name = gettext("Fechar a mensagem");
    close.set_tooltip_text(Some(&name));
    close.update_property(&[gtk::accessible::Property::Label(&name)]);
    notice.append(&words);
    for one in [&act, &close] {
        one.set_valign(gtk::Align::Center);
        notice.append(one);
    }
    let it = notice.downgrade();
    close.connect_clicked(move |_| {
        if let Some(notice) = it.upgrade() {
            notice.set_visible(false);
        }
    });
    (notice, words, act)
}

/// What the file of the library has, when it is not to be used as it is: the title, the text and whether to try again.
fn of_the_file(problem: &Problem) -> Option<(String, String, bool)> {
    match problem {
        Problem::Newer { .. } => Some((
            gettext("A biblioteca é de um Onda mais novo"),
            gettext(
                "Para usá-la, atualize o Onda. Nada nela foi mudado, e abrir arquivos continua funcionando.",
            ),
            false,
        )),
        Problem::Damaged(_) => Some((
            gettext("A biblioteca estava danificada"),
            gettext(
                "O Onda a guardou à parte e monta outra quando você tentar de novo ou abrir o Onda outra vez. Suas músicas não foram alteradas.",
            ),
            true,
        )),
        _ => None,
    }
}

/// The same with songs in the list, in one text.
fn stopped(problem: &Problem) -> (String, bool) {
    of_the_file(problem).map_or_else(not_updated, in_one)
}

/// The two sentences of the empty page, as the notice says them.
fn in_one((title, text, again): (String, String, bool)) -> (String, bool) {
    (format!("{title}. {text}"), again)
}

fn not_updated() -> (String, bool) {
    let words = gettext("A biblioteca parou de ser atualizada. O disco pode estar cheio.");
    (words, true)
}

fn did_not_open() -> (String, String, bool) {
    (
        gettext("A biblioteca não abriu"),
        gettext(
            "Outro programa pode estar usando o arquivo, ou o disco está cheio. Abrir arquivos continua funcionando.",
        ),
        true,
    )
}

/// Puts its song in a row.
fn draw(item: &gtk::ListItem, album: Option<&Album>) {
    let Some(row) = row_of(item) else { return };
    let line = line(&row, album);
    super::not_to_be_selected(&line);
    item.set_child(Some(&line));
    item.set_accessible_label(&row_name(&row, album));
    let why = row.song().away.then(out_of_reach).unwrap_or_default();
    item.set_accessible_description(&why);
}
