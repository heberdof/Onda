//! The window: the side bar that folds, the Fila, "Reproduzindo agora" without the side bar, the
//! settings page, and the control bar fixed at the bottom. Nothing here pretends to work: what is of a
//! later stage (the library's views, effects, the other parts of the settings) is not on the screen,
//! and the choice of the output mode is in the settings, off, and says what it needs.

mod agora;
mod albuns;
mod aurora;
mod bar;
mod biblioteca;
mod dither;
mod fila;
pub mod fine_scroll;
mod lyrics;
mod mini;
mod pastas;
pub mod refused;
pub mod second_click;
mod settings;
mod singing;
mod spotlight;
pub mod transport;
pub mod video;
pub mod warning;
mod wave;

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
};

use gtk::prelude::*;
use gtk4 as gtk;

/// The cover at `path`, whole. What plays shows it in several places, and each is told to show it again at every
/// change of the Fila: while one of them has it, it is not opened again. A cover's path changes with what is in it.
fn large_cover(path: &Path) -> Option<gtk::gdk::Texture> {
    type Shown = Option<(PathBuf, glib::WeakRef<gtk::gdk::Texture>)>;
    thread_local!(static SHOWN: RefCell<Shown> = const { RefCell::new(None) });
    SHOWN.with_borrow_mut(|shown| {
        if let Some((_, cover)) = shown.as_ref().filter(|(seen, _)| seen == path)
            && let Some(cover) = cover.upgrade()
        {
            return Some(cover);
        }
        let cover = gtk::gdk::Texture::from_filename(path).ok()?;
        *shown = Some((path.to_owned(), cover.downgrade()));
        Some(cover)
    })
}

pub use bar::{APP_ICON, Bar, Kind};
/// A layout of window buttons ("icon:minimize,maximize,close") without the program's icon.
fn without_icon(layout: &str) -> String {
    layout
        .split(':')
        .map(|side| {
            side.split(',')
                .filter(|b| b.trim() != "icon")
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
#[test]
fn the_icon_leaves_the_layout_and_the_buttons_stay_where_they_are() {
    assert_eq!(
        without_icon("icon:minimize,maximize,close"),
        ":minimize,maximize,close"
    );
    assert_eq!(without_icon("close,icon:"), "close:");
    assert_eq!(without_icon("menu:close"), "menu:close");
}

/// The Biá, the sabiá of KoemaOS, waving: the picture of an empty Fila.
pub const BIA_ICON: &str = "org.koema.Onda.Bia";
use biblioteca::Wish;
pub use biblioteca::{Biblioteca, NotAdded};
pub use fila::{FilaPage, came_unplayed};
pub use mini::{MINI_APP_ID, Mini, set_wayland_app_id};
pub use pastas::FoldersSection;
pub use refused::Asking;
pub use second_click::SecondClick;
pub use settings::SettingsPage;
pub use transport::Transport;
pub use video::VideoPage;
pub use warning::Warning;

use crate::{
    cover, failure,
    i18n::{fill, gettext},
    intake::{self, Intake},
    keeper::Keeper,
    look::{self, Look},
    opener::{Opener, SLOW},
    player::{Before, Event, Notice, OnRefusal, Player, State},
};

/// Gives a screen reader the action that GTK does not tell it of for this kind of widget: the same as a press of Enter.
fn let_a_reader_press(widget: &impl IsA<gtk::Widget>) {
    let press = gio::SimpleAction::new(&press_name(), None);
    let pressed = widget.upcast_ref::<gtk::Widget>().downgrade();
    press.connect_activate(move |_, _| {
        if let Some(widget) = pressed.upgrade().filter(|widget| widget.is_sensitive()) {
            widget.activate();
        }
    });
    let actions = gio::SimpleActionGroup::new();
    actions.add_action(&press);
    widget.insert_action_group("onda", Some(&actions));
}

/// The songs in a list are played, not selected: the toolkit says of each row that it is not, and that it could be. The
/// row is the toolkit's and has no owner before it is on the screen: to ask for it any earlier would be its end.
fn not_to_be_selected(line: &impl IsA<gtk::Widget>) {
    line.as_ref().connect_map(|line| {
        if let Some(row) = line.parent() {
            row.reset_state(gtk::AccessibleState::Selected);
        }
    });
}

/// The word that GTK has for it on its buttons, in the person's language: a screen reader may say it.
pub fn press_name() -> String {
    glib::dpgettext2(Some("gtk40"), "accessibility", "Click").into()
}

/// Makes the program's own icons known to GTK, so that they show even when Onda is not installed: the
/// three drawings travel inside the program and are put in a folder of Onda's own cache, which becomes
/// one more place where GTK looks for icons.
pub fn install_icons() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let root = glib::user_cache_dir().join("koema-onda").join("icons");
        let write = |sub: &str, name: &str, svg: &str| {
            let dir = root.join("hicolor").join(sub).join("apps");
            if std::fs::create_dir_all(&dir).is_ok() {
                let _ = std::fs::write(dir.join(name), svg);
            }
        };
        write(
            "scalable",
            "org.koema.Onda.svg",
            include_str!("../../data/org.koema.Onda.svg"),
        );
        write(
            "symbolic",
            "org.koema.Onda-symbolic.svg",
            include_str!("../../data/org.koema.Onda-symbolic.svg"),
        );
        write(
            "scalable",
            "org.koema.Onda.Bia.svg",
            include_str!("../../data/org.koema.Onda.Bia.svg"),
        );
        write(
            "symbolic",
            "org.koema.Onda.MiniPlayer-symbolic.svg",
            include_str!("../../data/org.koema.Onda.MiniPlayer-symbolic.svg"),
        );
        write(
            "symbolic",
            "org.koema.Onda.Biblioteca-symbolic.svg",
            include_str!("../../data/org.koema.Onda.Biblioteca-symbolic.svg"),
        );
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::IconTheme::for_display(&display).add_search_path(&root);
        }
        gtk::Window::set_default_icon_name(APP_ICON);
    });
}

/// Calls `watch` with `widget` about ten times a second for as long as the widget lives: how the
/// layout follows the widget's real width (a frame clock that is idle would not call it).
pub(crate) fn watch_size(widget: &impl IsA<gtk::Widget>, mut watch: impl FnMut(&gtk::Widget) + 'static) {
    let weak = widget.upcast_ref::<gtk::Widget>().downgrade();
    glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        match weak.upgrade() {
            Some(widget) => {
                watch(&widget);
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        }
    });
}

pub const APP_ID: &str = "org.koema.Onda";

/// Below this width (times the size of the text) the window folds the side bar by itself.
const FOLD_BELOW: f64 = 760.0;
/// The least height of the title bar, as the sheet has it.
const TITLE_BAR: i32 = 40;
/// Below this height the bar does not float: what the window needs and all of the room under a bar that floats, which is
/// 679, 705 and 730 points with the text at its three sizes. The window itself needs 12 less, for that room gives way,
/// and 15 less with the bar at the edges.
fn floats_from(text_scale: f64) -> f64 {
    577.0 + 102.0 * text_scale
}
/// Below this width (times the size of the text) the lyrics go under the cover.
const LYRICS_BELOW: f64 = 900.0;

#[cfg(feature = "test-hooks")]
pub use {biblioteca::OPENS_WITHIN, fila::PACE};

#[cfg(feature = "test-hooks")]
thread_local! {
    /// What was announced, also with nobody to tell.
    pub static ANNOUNCED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Has the screen reader say it: the role of a message does not make GTK tell it. It is the window that says it: a page
/// that was not shown yet, or that no reader looked at, says nothing. With the small window up, it is that one: nor does
/// a window that is away.
fn announce(page: &impl IsA<gtk::Widget>, words: &str) {
    #[cfg(feature = "test-hooks")]
    if !words.is_empty() {
        ANNOUNCED.with_borrow_mut(|all| all.push(words.to_owned()));
    }
    let shown = |window: gtk::Window| {
        if window.is_visible() {
            return Some(window);
        }
        window
            .application()?
            .windows()
            .into_iter()
            .find(|other| other.is_visible())
    };
    if let Some(window) = page.root().and_downcast().and_then(shown)
        && !words.is_empty()
        && can_announce(&window)
    {
        window.announce(words, gtk::AccessibleAnnouncementPriority::Medium);
    }
}

/// Whether GTK has whom to tell. With no accessibility bus it has a stand-in, made for its tests, that does not know how
/// to announce, and asking it ends the program.
fn can_announce(window: &gtk::Window) -> bool {
    use glib::translate::{ToGlibPtr, from_glib_full};
    let it = window.upcast_ref::<gtk::Accessible>();
    // SAFETY: the function gives a reference of its own, or nothing (which `at_context` does not expect)
    let context: Option<gtk::ATContext> =
        unsafe { from_glib_full(gtk::ffi::gtk_accessible_get_at_context(it.to_glib_none().0)) };
    context.is_some_and(|context| context.type_().name() != "GtkTestATContext")
}

/// The folder of KoemaOS's own settings, which Onda only reads.
fn koema_dir() -> PathBuf {
    glib::user_config_dir().join("koema")
}

/// The look the settings ask for now (the desktop's light and dark where there are none).
pub fn current_look() -> Look {
    look::read(&koema_dir(), desktop_is_dark())
}

#[derive(Clone)]
pub struct Ui {
    pub window: gtk::ApplicationWindow,
    pub player: Player,
    pub bar: Bar,
    pub biblioteca: Biblioteca,
    pub fila: FilaPage,
    /// The Fila there was before the library took its place, for as long as it can come back.
    before: Rc<RefCell<Option<Before>>>,
    /// How many times the Fila had changed when that was last looked at.
    told_of: Rc<Cell<u64>>,
    pub settings: SettingsPage,
    pub folders: FoldersSection,
    stack: gtk::Stack,
    sidebar: gtk::Box,
    pages: gtk::ListBox,
    /// The foot of the side bar: the settings.
    foot: gtk::ListBox,
    /// The mark of the program, its name and the fold.
    brand: gtk::Box,
    folded: Rc<Cell<bool>>,
    under_the_bar: gtk::Picture,
    /// The window lacks the height for the bar to float.
    low: Rc<Cell<bool>>,
    labels: Rc<Vec<gtk::Label>>,
    provider: gtk::CssProvider,
    opener: Rc<Opener>,
    agora: agora::Agora,
    pub video: VideoPage,
    /// The small floating window.
    pub mini: Mini,
    /// The title bar (the Moldura): it stays in a window and goes in full screen. It lies in the page,
    /// over the sky, not in a strip of its own above the window.
    header: gtk::HeaderBar,
    /// The sky of the cover's colours behind the whole window.
    aurora: aurora::Aurora,
    /// The page on the screen.
    page: Rc<Cell<Page>>,
    /// What the window showed before a video took it, to go back to when music comes after it.
    before_video: Rc<Cell<Option<Page>>>,
    /// The track of the video whose page was opened, while one plays.
    video_track: Rc<Cell<Option<u64>>>,
    /// Whether full screen is what the window was asked for (or what the compositor says it has).
    fullscreen: Rc<Cell<bool>>,
    /// The cookie GTK gave for the request to the session not to go idle, while a video plays: none
    /// when no request is made, and 0 when GTK has no way to make one on this display.
    awake: Rc<Cell<Option<u32>>>,
    /// How many times the look was applied to this window.
    applied: Rc<Cell<u32>>,
    /// The size of the text now (1.0, 1.25, 1.5): larger text asks for more room before the side bar folds.
    text_scale: Rc<Cell<f64>>,
    /// The volume warning, while it is on the screen.
    warning: Rc<RefCell<Option<Warning>>>,
    /// The question about the tracks the device does not take, while it is on the screen.
    asking: Rc<RefCell<Option<Asking>>>,
    /// The second press of a double click that opens or closes a window.
    pub second_click: Rc<SecondClick>,
    /// Set only by the tests of the whole program (feature `test-hooks`): the warning is answered
    /// "Continuar" as soon as it shows.
    #[cfg(feature = "test-hooks")]
    answers_the_warning: Rc<Cell<bool>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Biblioteca,
    Fila,
    Agora,
    Video,
    Settings,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Page::Biblioteca => "biblioteca",
            Page::Fila => "fila",
            Page::Agora => "agora",
            Page::Video => "video",
            Page::Settings => "settings",
        }
    }
}

impl Ui {
    pub fn new(app: &gtk::Application, player: &Player, look: &Look) -> Self {
        install_icons();
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Onda")
            .icon_name(APP_ICON)
            .default_width(1280)
            .default_height(800)
            .build();
        // no strip above the window: the buttons of the window sit in the page, over the sky
        // (a title bar that is not shown leaves the window its own drawn edges and no strip at all)
        let none = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        none.set_visible(false);
        window.set_titlebar(Some(&none));
        let header = gtk::HeaderBar::new();
        header.add_css_class("moldura");
        // the buttons of the window as the system lays them out, without the program's icon: its mark
        // is in the side layer
        if let Some(layout) = gtk::Settings::default().and_then(|s| s.gtk_decoration_layout()) {
            header.set_decoration_layout(Some(&without_icon(&layout)));
        }
        header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        let aurora = aurora::Aurora::new();

        let bar = Bar::new(player, Kind::Window);
        let biblioteca = Biblioteca::new();
        let fila = FilaPage::new(player);
        let agora = agora::Agora::new(&aurora, player);
        let settings = SettingsPage::new(player);
        let second_click = Rc::<SecondClick>::default();
        let folders = FoldersSection::new(&biblioteca, &second_click);
        settings.append(folders.root());
        let video = VideoPage::new(player).unwrap_or_else(|error| {
            // no picture, but the sound goes on
            eprintln!("{error}");
            VideoPage::with_frame(player, gtk::Box::new(gtk::Orientation::Vertical, 0).upcast())
        });
        // the thumbnail of a video in the bar of the window is a frame of it too
        bar.set_video_frames(video.paintable().as_ref());
        let mini = Mini::new(app, player, &bar.position.adjustment());
        let stack = gtk::Stack::new();
        stack.add_named(biblioteca.root(), Some(Page::Biblioteca.name()));
        stack.add_named(&fila.root, Some(Page::Fila.name()));
        stack.set_visible_child_name(Page::Fila.name());
        stack.add_named(&agora.root, Some(Page::Agora.name()));
        stack.add_named(&video.root, Some(Page::Video.name()));
        stack.add_named(&settings.root, Some(Page::Settings.name()));
        stack.set_hexpand(true);

        // the side bar: the library, the Fila and "Reproduzindo agora"
        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 8);
        sidebar.add_css_class("sidebar");
        sidebar.add_css_class("camada");
        // the name in it takes the room of its row, not of the window
        sidebar.set_hexpand(false);
        // the name of the program at the top of its layer, with the fold beside it
        let brand = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        brand.add_css_class("marca");
        let mark = gtk::Image::from_icon_name(APP_ICON);
        mark.set_pixel_size(28);
        mark.set_accessible_role(gtk::AccessibleRole::Presentation);
        let name = gtk::Label::new(Some("Onda"));
        name.add_css_class("marca-nome");
        name.set_hexpand(true);
        name.set_xalign(0.0);
        let fold = gtk::Button::from_icon_name("sidebar-show-symbolic");
        fold.add_css_class("flat");
        let fold_name = gettext("Recolher ou abrir a barra lateral");
        fold.set_tooltip_text(Some(&fold_name));
        fold.update_property(&[gtk::accessible::Property::Label(&fold_name)]);
        brand.append(&mark);
        brand.append(&name);
        brand.append(&fold);
        sidebar.append(&brand);
        let pages = gtk::ListBox::new();
        pages.add_css_class("sidebar-pages");
        // a row is chosen with Enter, a click or the space bar; passing over it with the keyboard chooses nothing
        pages.set_selection_mode(gtk::SelectionMode::None);
        // folded, the layer keeps the mark of the program and loses its name
        let mut labels = vec![name.clone()];
        for (icon, text) in [
            ("org.koema.Onda.Biblioteca-symbolic", gettext("Biblioteca")),
            ("view-list-symbolic", gettext("Fila")),
            ("audio-x-generic-symbolic", gettext("Reproduzindo agora")),
        ] {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            line.append(&gtk::Image::from_icon_name(icon));
            let label = gtk::Label::new(Some(&text));
            label.set_xalign(0.0);
            line.append(&label);
            labels.push(label);
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&line));
            row.update_property(&[gtk::accessible::Property::Label(&text)]);
            let_a_reader_press(&row);
            pages.append(&row);
        }
        sidebar.append(&pages);
        // it opens on the Fila
        if let Some(first) = pages.row_at_index(1) {
            first.add_css_class("current");
        }
        // at the foot of the side bar: the settings
        let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        spacer.set_vexpand(true);
        sidebar.append(&spacer);
        let foot = gtk::ListBox::new();
        foot.add_css_class("sidebar-pages");
        foot.set_selection_mode(gtk::SelectionMode::None);
        {
            let text = gettext("Configurações");
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            line.append(&gtk::Image::from_icon_name("preferences-system-symbolic"));
            let label = gtk::Label::new(Some(&text));
            label.set_xalign(0.0);
            line.append(&label);
            labels.push(label);
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&line));
            row.update_property(&[gtk::accessible::Property::Label(&text)]);
            let_a_reader_press(&row);
            foot.append(&row);
        }
        sidebar.append(&foot);

        let right = gtk::Box::new(gtk::Orientation::Vertical, 0);
        right.set_hexpand(true);
        right.append(&header);
        right.append(&stack);
        stack.set_vexpand(true);
        let middle = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        middle.append(&sidebar);
        middle.append(&right);
        middle.set_vexpand(true);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&middle);
        bar.root.add_css_class("barra-flutuante");
        content.append(&bar.root);
        // the room under the bar that floats gives way: as a margin it would be of the least height of the window, which a
        // low screen does not have, and a window that was made too high for its screen does not shrink again
        let under_the_bar = gtk::Picture::for_paintable(&gtk::gdk::Paintable::new_empty(0, 12));
        under_the_bar.set_can_target(false);
        under_the_bar.set_accessible_role(gtk::AccessibleRole::Presentation);
        content.append(&under_the_bar);
        // the layers float over the sky
        let sky = gtk::Overlay::new();
        sky.set_child(Some(&aurora));
        sky.add_overlay(&content);
        sky.set_measure_overlay(&content, true);
        window.set_child(Some(&sky));

        let provider = gtk::CssProvider::new();
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        cover::close_folder(&cover::cache_dir());
        let said_to = fila.clone();
        let opener = Rc::new(Opener::with_detail(
            player,
            &cover::cache_dir(),
            move |id, text, detail| said_to.say_unplayable(id, &text, &detail),
        ));
        second_click.watch(&window);
        second_click.watch(&mini.window);
        let ui = Self {
            window,
            player: player.clone(),
            bar,
            biblioteca,
            fila,
            before: Rc::default(),
            told_of: Rc::new(Cell::new(player.changes())),
            settings,
            folders,
            stack,
            sidebar,
            brand,
            pages,
            foot,
            folded: Rc::default(),
            under_the_bar,
            low: Rc::default(),
            labels: Rc::new(labels),
            provider,
            opener,
            agora,
            video,
            mini,
            header,
            aurora,
            page: Rc::new(Cell::new(Page::Fila)),
            before_video: Rc::default(),
            video_track: Rc::default(),
            awake: Rc::default(),
            fullscreen: Rc::default(),
            warning: Rc::default(),
            asking: Rc::default(),
            second_click,
            applied: Rc::default(),
            text_scale: Rc::new(Cell::new(1.0)),
            #[cfg(feature = "test-hooks")]
            answers_the_warning: Rc::default(),
        };
        ui.apply_look(look);
        ui.wire(&fold);
        ui.follow_the_settings();
        ui.refresh_all();
        ui
    }

    /// The look follows the settings of KoemaOS (the theme and the accessibility options, in the
    /// folder `koema` of the configuration) and the desktop's own light and dark, as they change with
    /// the window open. Once the window is gone it lets go of both: the first change after that finds it
    /// gone (a closure that holds the window keeps it from being disposed, so the closing itself is not
    /// told).
    fn follow_the_settings(&self) {
        type Following = Option<(gtk::gio::FileMonitor, Option<glib::SignalHandlerId>)>;
        let following: Rc<RefCell<Following>> = Rc::default();
        let stop = {
            let following = following.clone();
            move || {
                if let Some((monitor, id)) = following.borrow_mut().take() {
                    monitor.cancel();
                    if let (Some(id), Some(settings)) = (id, gtk::Settings::default()) {
                        settings.disconnect(id);
                    }
                }
            }
        };
        let window = self.window.clone().upcast::<gtk::Widget>();
        let ui = self.clone();
        let apply = {
            let stop = stop.clone();
            move || {
                if gtk::Window::list_toplevels().contains(&window) {
                    ui.apply_look(&current_look());
                } else {
                    stop();
                }
            }
        };
        let Ok(monitor) = gtk::gio::File::for_path(koema_dir())
            .monitor_directory(gtk::gio::FileMonitorFlags::NONE, None::<&gtk::gio::Cancellable>)
        else {
            return;
        };
        monitor.connect_changed({
            let apply = apply.clone();
            move |_, _, _, _| apply()
        });
        let id = gtk::Settings::default()
            .map(|settings| settings.connect_gtk_interface_color_scheme_notify(move |_| apply()));
        *following.borrow_mut() = Some((monitor, id));
        self.window.connect_destroy(move |_| stop());
    }

    fn wire(&self, fold: &gtk::Button) {
        // the player tells; the screen follows
        let ui = self.clone();
        self.player.connect(move |event| match event {
            Event::State(state) => {
                if *state == State::Playing {
                    ui.fila.forget_unplayed();
                }
                ui.forget_the_loss();
                ui.fila.name_things();
                ui.show_mode();
                ui.bar.show_state(*state);
                ui.agora.show_state(*state);
                ui.video.show_state(*state);
                ui.mini.show_state(*state);
                ui.sync_video();
            }
            Event::Current(_) | Event::Queue => {
                ui.forget_the_way_back();
                if ui.player.is_empty() {
                    ui.fila.forget_unplayed();
                }
                // what was on its way to a Fila that was emptied does not come, and nobody says so
                if !ui.opener.is_slow() {
                    ui.fila.show_waiting(false);
                }
                ui.close_question_if_gone();
                ui.show_mode();
                ui.refresh_all();
                ui.fila.mark_changed();
                ui.sync_video();
            }
            // the program's own volume moved; while the slider is the device's it does not follow it
            Event::Volume(volume) if ui.player.volume_applies() => {
                ui.video.show_volume(*volume);
                if (ui.bar.volume.value() - volume).abs() > 1e-9 {
                    ui.bar.volume.set_value(*volume);
                }
            }
            Event::Volume(_) => {}
            Event::Failed(at, reason) => {
                ui.failed_while_playing(*at, reason, |path| failure::at_playback(&path))
            }
            Event::Ended => {}
            Event::Seeked(_) => ui.agora.lyrics.follow(true),
            Event::Playback => {
                ui.bar.show_playback(&ui.player);
                ui.video.bar.show_playback(&ui.player);
                ui.mini
                    .transport
                    .show_playback(ui.player.repeat(), ui.player.shuffle());
                ui.refresh_all();
                ui.sync_video();
            }
            Event::Mode => {
                ui.forget_the_loss();
                ui.show_mode();
                ui.settings.show_state();
            }
            Event::DeviceVolume => ui.show_mode(),
            Event::NeedsConfirmation => ui.ask_the_volume(),
            Event::NeedsAnswer => ui.ask_what_to_do_with_the_refused(),
            Event::Notice(notice @ Notice::Refused { index, .. }) => {
                if let Some(track) = ui.player.tracks().get(*index) {
                    ui.fila.say_refused(track.id, &notice.say());
                }
            }
            Event::Notice(notice) => ui.fila.say(&notice.say()),
        });
        let ui = self.clone();
        fold.connect_clicked(move |_| ui.fold(!ui.folded.get()));
        let ui = self.clone();
        self.pages.connect_row_activated(move |_, row| {
            ui.show(match row.index() {
                0 => Page::Biblioteca,
                1 => Page::Fila,
                _ => Page::Agora,
            });
        });
        let ui = self.clone();
        self.foot
            .connect_row_activated(move |_, _| ui.show(Page::Settings));
        // the dot of the Sinal, shown in the exclusive mode, leads to where the mode is chosen
        let ui = self.clone();
        for signal in [&self.bar.signal, &self.video.bar.signal] {
            let ui = ui.clone();
            signal.connect_clicked(move |_| ui.show(Page::Settings));
        }
        let ui = self.clone();
        self.bar.open_now.connect_clicked(move |_| ui.show(Page::Agora));
        let ui = self.clone();
        self.agora.back.connect_clicked(move |_| ui.show(Page::Fila));
        // the video page: the way back leaves the video playing, and full screen by the button and the
        // double click; the keys are taken before the widgets see them, while the page is the one shown
        let ui = self.clone();
        self.video
            .back
            .connect_clicked(move |_| ui.show(ui.before_video.get().unwrap_or(Page::Fila)));
        for fullscreen in [&self.bar.fullscreen, &self.video.fullscreen] {
            let ui = self.clone();
            fullscreen.connect_clicked(move |_| ui.toggle_fullscreen());
        }
        // the small window: the button of the bars goes to it, its own button and its closing come back
        for mini in [&self.bar.mini, &self.video.bar.mini] {
            let ui = self.clone();
            mini.connect_clicked(move |_| ui.enter_mini());
        }
        let ui = self.clone();
        self.mini.back.connect_clicked(move |_| ui.leave_mini());
        self.mini.window.connect_close_request(|window| {
            // closing the small window is closing the program, as with the big one; the way back to the
            // big window is the small window's own button
            window.set_visible(false);
            if let Some(app) = window.application() {
                app.quit();
            }
            glib::Propagation::Stop
        });
        // closing the big window is closing the program: the small window and the warnings, hidden,
        // are the application's too and would keep it running with nothing on the screen
        self.window.connect_close_request(|window| {
            if let Some(app) = window.application() {
                app.quit();
            }
            glib::Propagation::Proceed
        });
        let ui = self.clone();
        self.video.connect_double_click(move || ui.toggle_fullscreen());
        let ui = self.clone();
        self.window
            .connect_fullscreened_notify(move |window| ui.fullscreen_changed(window.is_fullscreen()));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let ui = self.clone();
        keys.connect_key_pressed(move |_, key, _, state| ui.press_key(key, state));
        self.window.add_controller(keys);

        let ui = self.clone();
        let files = move || ui.choose(false);
        let ui = self.clone();
        let folders = move || ui.choose(true);
        let (f1, f2, f3) = (files.clone(), files.clone(), files.clone());
        let (d1, d2, d3) = (folders.clone(), folders.clone(), folders.clone());
        let ui = self.clone();
        self.biblioteca.connect_wish(move |wish| {
            let granting = ui.clone();
            ui.opener.after_the_kept(move || granting.grant(wish));
        });
        self.fila.open_files.connect_clicked(move |_| f1());
        self.fila.empty_open_files.connect_clicked(move |_| f2());
        self.fila.open_folder.connect_clicked(move |_| d1());
        self.fila.empty_open_folder.connect_clicked(move |_| d2());
        let [open_files, open_folder] = self.biblioteca.openers();
        open_files.connect_clicked(move |_| f3());
        open_folder.connect_clicked(move |_| d3());

        // the keyboard
        let actions: [(&str, &str, Rc<dyn Fn()>); 7] = [
            ("open-files", "<Ctrl>o", Rc::new(files)),
            ("open-folder", "<Ctrl><Shift>o", Rc::new(folders)),
            ("play-pause", "<Ctrl>space", {
                let p = self.player.clone();
                Rc::new(move || p.toggle())
            }),
            ("next", "<Ctrl>Right", {
                let p = self.player.clone();
                Rc::new(move || p.next())
            }),
            ("previous", "<Ctrl>Left", {
                let p = self.player.clone();
                Rc::new(move || p.previous())
            }),
            // ten seconds: Alt with the arrows (the arrows alone move five seconds in the video and
            // the sliders, Ctrl with them changes the track)
            ("back-10", "<Alt>Left", {
                let p = self.player.clone();
                Rc::new(move || p.skip(-transport::JUMP_SECONDS))
            }),
            ("forward-10", "<Alt>Right", {
                let p = self.player.clone();
                Rc::new(move || p.skip(transport::JUMP_SECONDS))
            }),
        ];
        if let Some(app) = self.window.application() {
            for (name, accel, run) in actions {
                let own = ["open-files", "open-folder"].contains(&name);
                for window in [
                    self.window.upcast_ref::<gtk::ApplicationWindow>(),
                    &self.mini.window,
                ] {
                    // opening files is the big window's; the small one has only what plays
                    if own && window == &self.mini.window {
                        continue;
                    }
                    let run = run.clone();
                    let action = gtk::gio::SimpleAction::new(name, None);
                    action.connect_activate(move |_, _| run());
                    window.add_action(&action);
                }
                app.set_accels_for_action(&format!("win.{name}"), &[accel]);
            }
        }

        // dropping files on the window
        let drop = gtk::DropTarget::new(gtk::gdk::FileList::static_type(), gtk::gdk::DragAction::COPY);
        let ui = self.clone();
        drop.connect_drop(move |_, value, _, _| ui.dropped(value));
        self.window.add_controller(drop);

        // a narrow window folds the side bar by itself
        let ui = self.clone();
        let was_narrow = Cell::new(false);
        let fold_if_narrow = Rc::new(move |width: i32| {
            let narrow = width > 0 && f64::from(width) < FOLD_BELOW * ui.text_scale.get();
            if narrow != was_narrow.replace(narrow) && narrow {
                ui.fold(true);
            }
        });
        // before it is first on the screen: folded later, it would have been made higher than it needs to be
        let fold = fold_if_narrow.clone();
        let ui = self.clone();
        self.window.connect_realize(move |window| {
            let (width, height) = window.default_size();
            fold(width);
            ui.float_if_there_is_room(height);
        });
        let ui = self.clone();
        watch_size(&self.window, move |window| {
            ui.make_room_for_the_lyrics();
            fold_if_narrow(window.width());
            ui.float_if_there_is_room(window.height());
        });
    }

    /// Shows the warning that the sound is about to go out at the device's own volume. "Continuar"
    /// lets the exclusive mode start; "Cancelar", the Escape key or closing the window turns the
    /// button off and nothing starts.
    fn ask_the_volume(&self) {
        if self.warning.borrow().is_some() {
            return;
        }
        let warning = Warning::new(self.window.upcast_ref());
        // the sheet of the look is for the classes of the main window: this one wears them too
        for class in self.window.css_classes() {
            warning.window.add_css_class(&class);
        }
        let answered = Rc::new(Cell::new(false));
        let answer = {
            let (ui, answered, window) = (self.clone(), answered.clone(), warning.window.clone());
            move |go: bool| {
                if answered.replace(true) {
                    return;
                }
                *ui.warning.borrow_mut() = None;
                ui.second_click.closes();
                window.close();
                if go {
                    ui.player.confirm_exclusive();
                } else {
                    ui.player.cancel_exclusive();
                }
            }
        };
        let (a, b, c) = (answer.clone(), answer.clone(), answer);
        warning.go.connect_clicked(move |_| a(true));
        warning.cancel.connect_clicked(move |_| b(false));
        // closing the window, with the button of the title bar or Escape, is "Cancelar"
        warning.window.connect_close_request(move |_| {
            c(false);
            glib::Propagation::Proceed
        });
        let keys = gtk::EventControllerKey::new();
        let window = warning.window.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                window.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        warning.window.add_controller(keys);
        self.second_click.watch(&warning.window);
        *self.warning.borrow_mut() = Some(warning.clone());
        self.second_click.changes();
        warning.window.present();
        #[cfg(feature = "test-hooks")]
        if self.answers_the_warning.get() {
            warning.go.emit_clicked();
        }
    }

    /// Shows the question about the tracks the device does not take (once for a Fila). "Pular estas",
    /// the Escape key and closing the window are the same answer; nothing plays until it is given.
    fn ask_what_to_do_with_the_refused(&self) {
        let Some(question) = self.player.question() else {
            return;
        };
        if let Some(asking) = self.asking() {
            let said = asking.song.text();
            asking.show(&question);
            if asking.song.text() != said {
                announce(&asking.skip, &asking.song.text());
            }
            return;
        }
        let asking = Asking::new(self.window.upcast_ref(), &question);
        // the sheet of the look is for the classes of the main window: this one wears them too
        for class in self.window.css_classes() {
            asking.window.add_css_class(&class);
        }
        let answered = Rc::new(Cell::new(false));
        let answer = {
            let (ui, answered, window) = (self.clone(), answered.clone(), asking.window.clone());
            move |answer: OnRefusal| {
                if answered.replace(true) {
                    return;
                }
                *ui.asking.borrow_mut() = None;
                ui.second_click.closes();
                window.close();
                ui.player.answer_refused(answer);
            }
        };
        let (a, b, c) = (answer.clone(), answer.clone(), answer);
        asking.skip.connect_clicked(move |_| a(OnRefusal::Skip));
        asking.shared.connect_clicked(move |_| b(OnRefusal::Shared));
        // closing the window, with the button of the title bar or Escape, is "Pular estas"
        asking.window.connect_close_request(move |_| {
            c(OnRefusal::Skip);
            glib::Propagation::Proceed
        });
        let keys = gtk::EventControllerKey::new();
        let window = asking.window.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                window.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        asking.window.add_controller(keys);
        self.second_click.watch(&asking.window);
        *self.asking.borrow_mut() = Some(asking.clone());
        self.second_click.changes();
        asking.window.present();
    }

    /// The question went away without an answer (the Fila was cleared, something else was asked for):
    /// its window goes too.
    fn close_question_if_gone(&self) {
        if self.player.question().is_some() {
            return;
        }
        let gone = self.asking.borrow_mut().take();
        if let Some(asking) = gone {
            asking.window.close();
        }
    }

    /// The question that is on the screen, if there is one.
    pub fn asking(&self) -> Option<Asking> {
        self.asking.borrow().clone()
    }

    /// The warning that is on the screen, if there is one.
    pub fn warning(&self) -> Option<Warning> {
        self.warning.borrow().clone()
    }

    /// For the tests of the whole program only: turns the exclusive button on as a click would, and
    /// has the warning answered "Continuar" when it shows, by clicking its own button.
    #[cfg(feature = "test-hooks")]
    pub fn click_through_for_tests(&self) {
        self.answers_the_warning.set(true);
        self.settings.exclusive.set_active(true);
    }

    /// Asks for files (or folders) in the file chooser, and opens them.
    pub fn choose(&self, folders: bool) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title(&if folders {
            gettext("Abrir pasta")
        } else {
            gettext("Abrir arquivos")
        });
        let ui = self.clone();
        let done = move |result: Result<gtk::gio::ListModel, glib::Error>| ui.chosen(result);
        if folders {
            dialog.select_multiple_folders(Some(&self.window), None::<&gtk::gio::Cancellable>, done);
        } else {
            dialog.open_multiple(Some(&self.window), None::<&gtk::gio::Cancellable>, done);
        }
    }

    /// A track failed while it played. The window says so at once when the track already carries the kind
    /// of failure (the reader found it); otherwise `diagnose` reads the file again off the main loop, so
    /// that the window keeps drawing and answering, and the message is said, and the kind kept on the
    /// track, when the answer arrives.
    pub fn failed_while_playing(
        &self,
        at: usize,
        reason: &str,
        diagnose: impl FnOnce(PathBuf) -> failure::Failure + Send + 'static,
    ) {
        let Some(track) = self.player.tracks().get(at).cloned() else {
            return;
        };
        let (ui, reason) = (self.clone(), reason.to_owned());
        let say = move |title: &str, kind: &failure::Failure| {
            ui.fila.say_skipped(
                track.id,
                &fill(
                    gettext("Não toca: {}. {} A Fila segue para a próxima."),
                    &[title, &kind.sentence()],
                ),
                &reason,
            );
        };
        if let Some(kind) = &track.failure {
            say(&track.title, kind);
            return;
        }
        let (player, path) = (self.player.clone(), track.path.clone());
        glib::spawn_future_local(async move {
            let kind = gtk::gio::spawn_blocking(move || diagnose(path))
                .await
                .unwrap_or(failure::Failure::Other);
            player.set_failure(track.id, kind.clone());
            say(&track.title, &kind);
        });
    }

    /// What the file chooser answered: the files open and the first plays; a closed chooser changes
    /// nothing; a chooser that could not be shown says so.
    pub fn chosen(&self, result: Result<gtk::gio::ListModel, glib::Error>) {
        self.second_click.closes();
        match intake::chosen(result) {
            intake::Chosen::Files(files) => self.take(files),
            intake::Chosen::Nothing => {}
            intake::Chosen::Failed => self.fila.say(&intake::chooser_failed()),
        }
    }

    /// What was dropped on the window. Whether the drop is taken: files and folders are, anything else
    /// (a text, a picture) and an empty list are not, and the window stays as it was.
    pub fn dropped(&self, value: &glib::Value) -> bool {
        let Ok(list) = value.get::<gtk::gdk::FileList>() else {
            return false;
        };
        let files = Intake::from_files(list.files());
        if files.is_empty() {
            return false;
        }
        self.take(files);
        true
    }

    /// Opens what was handed over and plays the first of it; says what had to be left out.
    pub fn take(&self, files: Intake) {
        if files.is_empty() {
            return;
        }
        self.open_and_say(&files.paths, &files.said(), true);
    }

    /// Brings back the Fila of the last session, and keeps this one's for the next.
    pub fn keep_fila(&self, data_home: &Path) -> Keeper {
        Keeper::start(data_home, &self.player, &self.opener)
    }

    /// Opens files and folders into the Fila; with `play`, the first of them starts playing.
    pub fn open_paths(&self, paths: &[PathBuf], play: bool) {
        self.open_and_say(paths, "", play);
    }

    fn open_and_say(&self, paths: &[PathBuf], extra: &str, play: bool) {
        // the Fila first: a video that starts takes the window from there
        self.show(Page::Fila);
        let (fila, extra) = (self.fila.clone(), extra.to_owned());
        let player = self.player.clone();
        self.opener.open(paths, play, move |opened| {
            // with a song playing, "without playing" would be read of what is heard
            let unplayed = opened.unplayed && player.state() != State::Playing;
            let unplayed = unplayed.then(fila::came_unplayed).unwrap_or_default();
            let said = [unplayed, opened.said, extra]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            // one that came late leaves what a newer one said
            if opened.late {
                fila.say_left_out_too(&said);
            } else {
                fila.say_left_out(&said);
            }
        });
        let (fila, opener) = (self.fila.clone(), Rc::downgrade(&self.opener));
        glib::spawn_future_local(async move {
            glib::timeout_future(SLOW).await;
            if opener.upgrade().is_some_and(|opener| opener.is_slow()) {
                fila.show_waiting(true);
            }
        });
    }

    /// Whether something that was opened is not in the Fila yet.
    pub fn is_opening(&self) -> bool {
        self.opener.is_opening()
    }

    /// The window follows what plays: a video takes it, and what it showed before comes back when
    /// the video is over or a music track follows. Also asks the session to keep the screen awake
    /// while a video plays.
    fn sync_video(&self) {
        let track = self.player.current_track();
        let state = self.player.state();
        let wanted = state != State::Stopped
            && self.player.pipeline_has_picture()
            && track.as_ref().is_some_and(|t| t.problem.is_none());
        let id = track.as_ref().map(|track| track.id);
        match (wanted, self.video_track.get()) {
            (true, Some(shown)) if Some(shown) == id => {}
            (true, shown) => {
                if shown.is_none() {
                    self.before_video
                        .set(Some(self.page.get()).filter(|page| *page != Page::Video));
                }
                self.video_track.set(id);
                self.show(Page::Video);
            }
            (false, Some(_)) => {
                self.video_track.set(None);
                if self.page.get() == Page::Video {
                    self.show(self.before_video.get().unwrap_or(Page::Fila));
                }
            }
            (false, None) => {}
        }
        self.video.show_track(
            track.as_ref(),
            self.player.can_go_next(),
            self.player.can_go_previous(),
        );
        self.show_in_mini();
        self.keep_awake(wanted && state == State::Playing);
    }

    /// Asks the session not to let the screen go idle (GTK's own way: on Wayland the compositor's
    /// idle-inhibit protocol), or stops asking.
    fn keep_awake(&self, on: bool) {
        let Some(app) = self.window.application() else {
            return;
        };
        match (on, self.awake.get()) {
            (true, None) => {
                let cookie = app.inhibit(
                    Some(&self.window),
                    gtk::ApplicationInhibitFlags::IDLE,
                    Some(&gettext("Tocando um vídeo")),
                );
                self.awake.set(Some(cookie));
            }
            (false, Some(cookie)) => {
                if cookie != 0 {
                    app.uninhibit(cookie);
                }
                self.awake.set(None);
            }
            _ => {}
        }
    }

    /// Whether the program is asking GTK to keep the screen awake now.
    pub fn is_keeping_awake(&self) -> bool {
        self.awake.get().is_some()
    }

    /// What GTK answered to the request: a cookie, or 0 where its display has no way to ask.
    pub fn awake_cookie(&self) -> Option<u32> {
        self.awake.get()
    }

    pub fn current_page(&self) -> Page {
        self.page.get()
    }

    /// The big window goes away and the small one comes (music: the cover and the title; video: the
    /// picture). The sound goes on as it was.
    pub fn enter_mini(&self) {
        if self.player.current_track().is_none() {
            return;
        }
        self.set_fullscreen(false);
        self.show_in_mini();
        self.second_click.changes();
        self.window.set_visible(false);
        self.mini.window.present();
    }

    /// The small window goes away and the big one is back.
    pub fn leave_mini(&self) {
        self.second_click.closes();
        self.mini.window.set_visible(false);
        self.window.present();
    }

    pub fn is_mini(&self) -> bool {
        self.mini.window.is_visible()
    }

    /// Puts the window of the program on the screen: the big one, also when the small one was up.
    pub fn present(&self) {
        if self.is_mini() {
            self.second_click.closes();
            self.mini.window.set_visible(false);
        }
        self.window.present();
    }

    fn show_in_mini(&self) {
        self.mini.show_track(
            self.player.current_track().as_ref(),
            self.video.paintable().as_ref(),
            self.player.can_go_next(),
            self.player.can_go_previous(),
        );
    }

    /// Full screen in and out: the video page has one, and so has "Reproduzindo agora" (music).
    pub fn toggle_fullscreen(&self) {
        self.set_fullscreen(!self.fullscreen.get());
    }

    /// Asks the compositor for full screen (or to leave it); the window shows only the frame at once.
    pub fn set_fullscreen(&self, on: bool) {
        if on == self.fullscreen.get() {
            return;
        }
        if on && !matches!(self.page.get(), Page::Video | Page::Agora) {
            // from another page, the one that fills the monitor is what plays now
            if self.player.current_track().is_none() {
                return;
            }
            self.show(Page::Agora);
        }
        if on {
            self.window.fullscreen();
        } else {
            self.window.unfullscreen();
        }
        self.fullscreen_changed(on);
    }

    /// Whether the window was asked for full screen and not asked to leave it since.
    pub fn wants_fullscreen(&self) -> bool {
        self.fullscreen.get()
    }

    /// Full screen begins or ends, asked by the person or told by the compositor: in full screen only
    /// the frame stays on the screen, with no title bar.
    fn fullscreen_changed(&self, on: bool) {
        self.fullscreen.set(on);
        self.header.set_visible(!on);
        self.bar.show_fullscreen(on);
        self.video.show_fullscreen(on);
    }

    /// A key pressed in the window, before the widgets see it: the video page takes its own.
    pub fn press_key(&self, key: gtk::gdk::Key, state: gtk::gdk::ModifierType) -> glib::Propagation {
        use video::Action;
        if self.page.get() == Page::Agora {
            // "Reproduzindo agora" has full screen and the way out of it; its other keys are the widgets'
            let modified = state.intersects(
                gtk::gdk::ModifierType::CONTROL_MASK
                    | gtk::gdk::ModifierType::ALT_MASK
                    | gtk::gdk::ModifierType::META_MASK,
            );
            let on_text = gtk::prelude::GtkWindowExt::focus(&self.window)
                .is_some_and(|w| w.is::<gtk::Editable>() || w.is::<gtk::Text>());
            return match video::key_action(key).filter(|_| !modified && !on_text) {
                Some(video::Action::Fullscreen) => {
                    self.toggle_fullscreen();
                    glib::Propagation::Stop
                }
                Some(video::Action::Leave) if self.fullscreen.get() => {
                    self.set_fullscreen(false);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            };
        }
        if self.page.get() != Page::Video {
            return glib::Propagation::Proceed;
        }
        self.video.activity_at(std::time::Instant::now());
        let modified = state.intersects(
            gtk::gdk::ModifierType::CONTROL_MASK
                | gtk::gdk::ModifierType::ALT_MASK
                | gtk::gdk::ModifierType::META_MASK,
        );
        let Some(action) = video::key_action(key).filter(|_| !modified) else {
            return glib::Propagation::Proceed;
        };
        // a button with the focus takes the space bar itself, a scale the arrows
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let on_button = focus.as_ref().is_some_and(|w| w.is::<gtk::Button>());
        let on_scale = focus.as_ref().is_some_and(|w| w.is::<gtk::Scale>());
        match action {
            Action::PlayPause if on_button => return glib::Propagation::Proceed,
            Action::Back | Action::Forward | Action::VolumeUp | Action::VolumeDown if on_scale => {
                return glib::Propagation::Proceed;
            }
            Action::Leave if !self.fullscreen.get() => return glib::Propagation::Proceed,
            Action::Fullscreen => self.toggle_fullscreen(),
            Action::Leave => self.set_fullscreen(false),
            other => self.video.do_action(other),
        }
        glib::Propagation::Stop
    }

    /// Does to the Fila what the person asks for in the library.
    fn grant(&self, wish: Wish) {
        match wish {
            Wish::Play(tracks, at) => {
                // a list of the library that nothing was added to is not what the person would miss: the way back stays
                // the one to the Fila there was before it
                let kept = self.before.take();
                let left = self.player.replace(tracks, at);
                *self.before.borrow_mut() = Some(kept.unwrap_or(left));
                self.fila.bring();
                self.biblioteca.say_replaced();
            }
            Wish::Append(track) => {
                let title = track.title.clone();
                self.player.append(vec![*track]);
                self.biblioteca.say_added(&title);
            }
            Wish::Undo => {
                let before = self.before.take();
                if let Some(before) = before {
                    self.opener.restore(before);
                    self.fila.bring();
                }
            }
        }
        self.told_of.set(self.player.changes());
    }

    /// Something else came to the Fila, or left it: there is no way back to the one before.
    fn forget_the_way_back(&self) {
        if self.told_of.replace(self.player.changes()) != self.player.changes() {
            self.before.take();
            self.biblioteca.forget_what_was_said();
        }
    }

    pub fn show(&self, page: Page) {
        // "Reproduzindo agora" of a video is the video
        let page = if page == Page::Agora && self.video_track.get().is_some() {
            Page::Video
        } else {
            page
        };
        self.page.set(page);
        self.stack.set_visible_child_name(page.name());
        self.aurora.set_strength(if page == Page::Agora {
            aurora::FULL
        } else {
            aurora::SOFT
        });
        self.sidebar
            .set_visible(matches!(page, Page::Biblioteca | Page::Fila | Page::Settings));
        self.bar.root.set_visible(page != Page::Video);
        self.lay_the_bar();
        if page == Page::Video {
            self.video.entered();
        } else if page != Page::Agora {
            self.set_fullscreen(false);
        }
        if page == Page::Settings {
            // the list of devices is asked for now, when the person looks at it
            self.settings.refresh();
            self.folders.refresh();
        }
        if let Some(row) = self.foot.row_at_index(0) {
            if page == Page::Settings {
                row.add_css_class("current");
            } else {
                row.remove_css_class("current");
            }
        }
        for (at, name) in [(0, Page::Biblioteca), (1, Page::Fila), (2, Page::Agora)] {
            if let Some(row) = self.pages.row_at_index(at) {
                if name == page {
                    row.add_css_class("current");
                } else {
                    row.remove_css_class("current");
                }
            }
        }
    }

    fn float_if_there_is_room(&self, height: i32) {
        // in full screen there is no title bar to leave room for
        let title_bar = if self.header.is_visible() { 0 } else { TITLE_BAR };
        let low = height > 0 && f64::from(height + title_bar) < floats_from(self.text_scale.get());
        if low != self.low.replace(low) {
            self.lay_the_bar();
        }
    }

    /// A narrow window gives the bar its whole width, and a low one its whole height: no room is left to float.
    fn lay_the_bar(&self) {
        let floats = !self.folded.get() && !self.low.get();
        if floats {
            self.bar.root.remove_css_class("estreita");
        } else {
            self.bar.root.add_css_class("estreita");
        }
        self.under_the_bar
            .set_visible(floats && self.bar.root.is_visible());
    }

    pub fn fold(&self, folded: bool) {
        self.folded.set(folded);
        if folded {
            self.sidebar.add_css_class("narrow");
        } else {
            self.sidebar.remove_css_class("narrow");
        }
        self.lay_the_bar();
        // folded it is as wide as one icon: the fold goes under the mark, and each icon to the middle of its row
        let (along, place) = if folded {
            (gtk::Orientation::Vertical, gtk::Align::Center)
        } else {
            (gtk::Orientation::Horizontal, gtk::Align::Fill)
        };
        self.brand.set_orientation(along);
        for label in self.labels.iter() {
            label.set_visible(!folded);
            if let Some(line) = label.parent() {
                line.set_halign(place);
            }
        }
    }

    /// Whether the title bar is shown: it is in a window, and goes in full screen.
    pub fn header_shown(&self) -> bool {
        self.header.is_visible()
    }

    pub fn is_folded(&self) -> bool {
        self.folded.get()
    }

    /// The list of the mode, in the bar of the window and in the one over the video.
    /// The device was lost, or could not be had: over when the music plays again.
    fn forget_the_loss(&self) {
        if self.player.has_its_output() {
            match self.player.last_notice() {
                None | Some(Notice::Refused { .. }) => {}
                Some(notice) => self.fila.forget(&notice.say()),
            }
        }
    }

    fn show_mode(&self) {
        self.settings.show_mode();
        self.bar.show_mode(&self.player);
        self.video.bar.show_mode(&self.player);
    }

    fn refresh_all(&self) {
        let track = self.player.current_track();
        self.bar.show_track(
            track.as_ref(),
            self.player.can_go_next(),
            self.player.can_go_previous(),
        );
        self.agora.show_track(track.as_ref());
        self.fila.refresh();
    }

    /// Whether something will wake by itself to show the next line of the lyrics.
    #[cfg(feature = "test-hooks")]
    pub fn lyrics_wait(&self) -> bool {
        self.agora.lyrics.is_waiting()
    }

    fn make_room_for_the_lyrics(&self) {
        let width = f64::from(self.window.width());
        self.agora
            .show_narrow(width > 0.0 && width < LYRICS_BELOW * self.text_scale.get());
    }

    /// How many times the look was applied to this window since it was made.
    pub fn looks_applied(&self) -> u32 {
        self.applied.get()
    }

    /// Takes the look in: the sheet, the classes of the window, light or dark, the size of the text
    /// and whether anything animates.
    pub fn apply_look(&self, look: &Look) {
        self.applied.set(self.applied.get() + 1);
        self.text_scale.set(look.text_scale);
        self.biblioteca.grow_covers(look.text_scale);
        self.make_room_for_the_lyrics();
        self.provider.load_from_string(&look::css(look));
        for class in ["escuro", "claro"] {
            self.window.remove_css_class(class);
        }
        for class in look::classes(look) {
            self.window.add_css_class(class);
        }
        for class in ["escuro", "claro"] {
            self.mini.window.remove_css_class(class);
        }
        for class in look::classes(look) {
            self.mini.window.add_css_class(class);
        }
        if let Some(settings) =
            gtk::Settings::for_display(&gtk::prelude::WidgetExt::display(&self.window)).into()
        {
            let settings: gtk::Settings = settings;
            let scheme = if look.dark {
                gtk::InterfaceColorScheme::Dark
            } else {
                gtk::InterfaceColorScheme::Light
            };
            // setting it again, even to the same value, tells whoever follows it, who applies the look
            // again: only a change is set
            if settings.gtk_interface_color_scheme() != scheme {
                settings.set_gtk_interface_color_scheme(scheme);
            }
            settings.set_gtk_enable_animations(look.animates());
            settings.set_gtk_xft_dpi((96.0 * 1024.0 * look.text_scale).round() as i32);
        }
    }
}

/// Whether the desktop prefers the dark look, for where there is no KoemaOS to say.
pub fn desktop_is_dark() -> bool {
    match gtk::Settings::default() {
        Some(settings) => match settings.gtk_interface_color_scheme() {
            gtk::InterfaceColorScheme::Dark => true,
            gtk::InterfaceColorScheme::Light => false,
            _ => false,
        },
        None => false,
    }
}
