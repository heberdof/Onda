//! The albums of the library, as cards with their covers. A cover is looked for when its card is near the screen, away
//! from the thread of the window, and the last card to come goes first: a long way scrolled does not wait for the covers
//! it went by.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gtk::{gdk, gio, prelude::*};
use gtk4 as gtk;

use super::bar::NO_COVER;
use crate::{
    cover,
    shelf::{Album, AlbumId, Changes},
};

/// The side of a cover, with the text in its own size.
pub(super) const SIDE: i32 = 148;

/// The side of the note in the place of a cover that there is not.
const NOTE: i32 = 56;

/// How many covers are looked for at the same time.
const AT_ONCE: usize = 2;

/// Finds the covers and puts them in their places.
#[derive(Clone, Default)]
pub(super) struct Covers(Rc<Finding>);

#[derive(Default)]
struct Finding {
    wanted: RefCell<Vec<(PathBuf, glib::WeakRef<gtk::Image>)>>,
    busy: Cell<usize>,
    /// Whether they are looked for in a moment.
    soon: Cell<bool>,
    /// The ones on the screen: a card that is drawn again has its cover at once.
    shown: RefCell<HashMap<PathBuf, glib::WeakRef<gdk::Texture>>>,
}

/// Puts `cover` in its place, over the whole of it.
fn put(image: &gtk::Image, cover: &gdk::Texture) {
    image.set_paintable(Some(cover));
    image.set_pixel_size(image.width_request());
    image.remove_css_class("sem-capa");
}

impl Covers {
    /// The place of the cover of `album`, as big as `side`: a quiet frame with a note in it until the cover comes, if it
    /// has one.
    pub fn of(&self, album: &Album, side: i32) -> gtk::Image {
        let image = gtk::Image::from_icon_name(NO_COVER);
        image.set_pixel_size(NOTE);
        image.set_size_request(side, side);
        image.add_css_class("sem-capa");
        image.set_overflow(gtk::Overflow::Hidden);
        image.add_css_class("capa-album");
        image.set_accessible_role(gtk::AccessibleRole::Presentation);
        if let Some(row) = album.rows.iter().find(|row| !row.song().away) {
            let sound = row.song().sound.clone();
            let shown = self.0.shown.borrow().get(&sound).and_then(glib::WeakRef::upgrade);
            if let Some(cover) = shown {
                put(&image, &cover);
                return image;
            }
            self.0.wanted.borrow_mut().push((sound, image.downgrade()));
            // it is in its place only when it is shown
            let covers = Rc::downgrade(&self.0);
            image.connect_map(move |_| {
                if let Some(covers) = covers.upgrade() {
                    Self(covers).look_soon();
                }
            });
        }
        image
    }

    /// Looks for the covers once the cards are in their places, and once for many of them.
    fn look_soon(&self) {
        if self.0.soon.replace(true) {
            return;
        }
        let covers = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(50), move || {
            covers.0.soon.set(false);
            covers.look();
        });
    }

    /// The last cover to be wanted by a card near the screen. The others wait for their cards to come: the grid makes
    /// many more than it shows.
    fn next(&self) -> Option<(PathBuf, glib::WeakRef<gtk::Image>)> {
        let mut wanted = self.0.wanted.borrow_mut();
        wanted.retain(|(_, place)| place.upgrade().is_some());
        let at = wanted
            .iter()
            .rposition(|(_, place)| place.upgrade().is_some_and(|image| is_near(&image)))?;
        Some(wanted.remove(at))
    }

    fn look(&self) {
        while self.0.busy.get() < AT_ONCE {
            let Some((sound, place)) = self.next() else {
                return;
            };
            self.0.busy.set(self.0.busy.get() + 1);
            let covers = self.clone();
            glib::spawn_future_local(async move {
                let of = sound.clone();
                let found = gio::spawn_blocking(move || texture(&of)).await;
                if let (Ok(Some(found)), Some(image)) = (found, place.upgrade()) {
                    put(&image, &found);
                    let mut shown = covers.0.shown.borrow_mut();
                    shown.retain(|_, cover| cover.upgrade().is_some());
                    shown.insert(sound, found.downgrade());
                }
                covers.0.busy.set(covers.0.busy.get() - 1);
                covers.look();
            });
        }
    }
}

/// Whether it is on the screen, or no farther from it than half of what is seen.
fn is_near(image: &gtk::Image) -> bool {
    let Some(view) = image.ancestor(gtk::ScrolledWindow::static_type()) else {
        return image.is_mapped();
    };
    let half = view.height() as f32 / 2.0;
    image.is_mapped()
        && image
            .compute_bounds(&view)
            .is_some_and(|place| place.y() + place.height() > -half && place.y() < 3.0 * half)
}

fn texture(sound: &Path) -> Option<gdk::Texture> {
    gdk::Texture::from_filename(cover::for_card(&cover::cache_dir(), sound)?).ok()
}

/// The cards.
pub(super) struct Albuns {
    pub root: gtk::ScrolledWindow,
    pub grid: gtk::GridView,
    /// One for each card, with the album in it.
    places: gio::ListStore,
    /// The cards that are made: the ones near the screen.
    made: Rc<RefCell<Vec<gtk::ListItem>>>,
    pub covers: Covers,
    /// The side of a cover, which grows with the text.
    side: Rc<Cell<i32>>,
}

fn album_of(item: &glib::Object) -> Option<Arc<Album>> {
    let held = item.downcast_ref::<glib::BoxedAnyObject>()?;
    let album = held.borrow::<Arc<Album>>().clone();
    Some(album)
}

/// Puts its album in a card.
fn draw(item: &gtk::ListItem, covers: &Covers, side: i32) {
    let Some(album) = item.item().as_ref().and_then(album_of) else {
        return;
    };
    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("cartao-album");
    card.set_halign(gtk::Align::Center);
    let cover = covers.of(&album, side);
    cover.set_margin_bottom(8);
    card.append(&cover);
    for (words, class) in [(&album.name, "faixa-titulo"), (&album.artist, "faixa-info")] {
        let label = gtk::Label::builder()
            .label(words)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            // as wide as the cover, whatever it says
            .max_width_chars(1)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        label.add_css_class(class);
        card.append(&label);
    }
    card.set_tooltip_text(Some(&album.name));
    if album.away() {
        card.add_css_class("faixa-ausente");
        card.set_tooltip_text(Some(&format!(
            "{}\n{}",
            album.name,
            super::biblioteca::out_of_reach()
        )));
    }
    super::not_to_be_selected(&card);
    item.set_child(Some(&card));
    item.set_accessible_label(&super::biblioteca::album_name(&album));
}

impl Albuns {
    /// `open` is told which album the person goes to.
    pub fn new(open: impl Fn(Arc<Album>) + Clone + 'static) -> Self {
        let places = gio::ListStore::new::<glib::Object>();
        let made = Rc::<RefCell<Vec<gtk::ListItem>>>::default();
        let covers = Covers::default();
        let factory = gtk::SignalListItemFactory::new();
        let side = Rc::new(Cell::new(SIDE));
        let (kept, finds, wide) = (made.clone(), covers.clone(), side.clone());
        factory.connect_bind(move |_, item| {
            let item: &gtk::ListItem = item.downcast_ref().expect("the cards of a grid");
            kept.borrow_mut().push(item.clone());
            draw(item, &finds, wide.get());
        });
        let kept = made.clone();
        factory.connect_unbind(move |_, item| {
            let item: &gtk::ListItem = item.downcast_ref().expect("the cards of a grid");
            kept.borrow_mut().retain(|other| other != item);
            item.set_child(None::<&gtk::Widget>);
        });
        let grid = gtk::GridView::builder()
            .model(&gtk::NoSelection::new(Some(places.clone())))
            .factory(&factory)
            .max_columns(12)
            .single_click_activate(true)
            .tab_behavior(gtk::ListTabBehavior::Item)
            .build();
        grid.add_css_class("albuns");
        let (list, act) = (places.clone(), open.clone());
        grid.connect_activate(move |_, at| {
            if let Some(album) = list.item(at).as_ref().and_then(album_of) {
                act(album);
            }
        });
        // the space opens as Enter does
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let cards = made.clone();
        keys.connect_key_pressed(move |keys, key, _, state| {
            let held = state & gtk::accelerator_get_default_mod_mask();
            let grid = keys.widget().and_downcast::<gtk::GridView>();
            let card = grid.and_then(|grid| grid.focus_child()?.first_child());
            if key != gdk::Key::space || !held.is_empty() || card.is_none() {
                return glib::Propagation::Proceed;
            }
            let item = cards.borrow().iter().find(|item| item.child() == card).cloned();
            if let Some(album) = item.and_then(|item| album_of(&item.item()?)) {
                open(album);
            }
            glib::Propagation::Stop
        });
        grid.add_controller(keys);
        let root = gtk::ScrolledWindow::builder()
            .child(&grid)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        // other cards are near the screen
        let finds = covers.clone();
        root.connect_map(move |_| finds.look_soon());
        let finds = covers.clone();
        root.vadjustment()
            .connect_value_changed(move |_| finds.look_soon());
        let finds = covers.clone();
        root.vadjustment().connect_changed(move |_| finds.look_soon());
        Self {
            root,
            grid,
            places,
            made,
            covers,
            side,
        }
    }

    /// Has the covers grow with the text: the words under them, as wide as they are, say as much.
    pub fn grow(&self, text_scale: f64) {
        let side = (f64::from(SIDE) * text_scale).round() as i32;
        if self.side.replace(side) != side {
            for item in self.made.borrow().iter() {
                draw(item, &self.covers, side);
            }
        }
    }

    /// Shows `albums`: `changes` are from the ones before, or all of them are other ones.
    pub fn put(&self, albums: &[Arc<Album>], changes: Option<Changes>) {
        let kept = changes.is_some();
        let changes = changes.unwrap_or_else(|| Changes::all(self.places.n_items() as usize, albums.len()));
        let held = |album: &Arc<Album>| glib::BoxedAnyObject::new(album.clone()).upcast::<glib::Object>();
        for &(at, gone, came) in &changes.splices {
            let new: Vec<_> = albums[at..at + came].iter().map(held).collect();
            self.places.splice(at as u32, gone as u32, &new);
        }
        for &at in &changes.again {
            if let Some(held) = self.places.item(at as u32).and_downcast::<glib::BoxedAnyObject>() {
                held.replace(albums[at].clone());
            }
        }
        let again = |item: &&gtk::ListItem| changes.again.binary_search(&(item.position() as usize)).is_ok();
        for item in self.made.borrow().iter().filter(again) {
            draw(item, &self.covers, self.side.get());
        }
        if !kept && self.places.n_items() > 0 {
            self.grid.scroll_to(0, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// Goes to the card of an album, or of the first; `keyboard`: the keyboard too.
    pub fn go_to(&self, id: &AlbumId, keyboard: bool) {
        let at = self
            .places
            .iter::<glib::Object>()
            .position(|item| item.is_ok_and(|item| album_of(&item).is_some_and(|album| album.id == *id)));
        // the flag says which card has it when the grid has it; it also takes it from elsewhere, if a card had it before
        let flags = match keyboard {
            true => gtk::ListScrollFlags::FOCUS,
            false => gtk::ListScrollFlags::NONE,
        };
        if self.places.n_items() > 0 {
            self.grid.scroll_to(at.unwrap_or(0) as u32, flags, None);
        }
        if keyboard {
            self.grid.grab_focus();
        }
    }
}
