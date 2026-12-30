//! The ring of the keyboard focus is drawn around what has the focus and nothing else: read from
//! what GTK draws, at every stop of the Tab key.

mod common;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    library::{Kept, Song},
    look::Look,
    player::Player,
    track::Track,
    ui::{Page, Ui},
};

/// The window as pixels, the clipping of its boxes done: what of the ring is left to see.
fn pixels(window: &gtk::ApplicationWindow, context: &glib::MainContext) -> Vec<u8> {
    pump(context, 30);
    redraw(window.upcast_ref());
    let snapshot = gtk::Snapshot::new();
    let mut child = window.first_child();
    while let Some(part) = child {
        window.snapshot_child(&part, &snapshot);
        child = part.next_sibling();
    }
    let (width, height) = (window.width(), window.height());
    let renderer = gtk::gsk::CairoRenderer::new();
    renderer.realize(None::<&gtk::gdk::Surface>).unwrap();
    let all = gtk::graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
    let texture = renderer.render_texture(snapshot.to_node().unwrap(), Some(&all));
    let mut pixels = vec![0; (width * height * 4) as usize];
    texture.download(&mut pixels, width as usize * 4);
    renderer.unrealize();
    pixels
}

/// Makes every widget draw itself again, not hand out what it drew last.
fn redraw(widget: &gtk::Widget) {
    widget.queue_draw();
    let mut child = widget.first_child();
    while let Some(part) = child {
        redraw(&part);
        child = part.next_sibling();
    }
}

/// The button that shows the albums, somewhere in `widget`.
fn albums(widget: &gtk::Widget) -> Option<gtk::ToggleButton> {
    let button = widget.downcast_ref::<gtk::ToggleButton>();
    if let Some(button) = button.filter(|button| button.label().is_some_and(|label| label == "Álbuns")) {
        return Some(button.clone());
    }
    std::iter::successors(widget.first_child(), |child| child.next_sibling()).find_map(|child| albums(&child))
}

/// The width of each line of the ring's width and colour that GTK draws in `window` as it is now.
/// The window is asked to draw at once: a display nobody looks at paints a frame only about once a
/// second.
fn rings(window: &gtk::ApplicationWindow, context: &glib::MainContext, accent: &str) -> Vec<f32> {
    let mut node = None;
    wait(context, 30, "the window draws something", || {
        pump(context, 30);
        redraw(window.upcast_ref());
        let snapshot = gtk::Snapshot::new();
        let mut child = window.first_child();
        while let Some(part) = child {
            window.snapshot_child(&part, &snapshot);
            child = part.next_sibling();
        }
        node = snapshot.to_node();
        node.is_some()
    });
    String::from_utf8_lossy(&node.unwrap().serialize())
        .split("border {")
        .skip(1)
        .filter_map(|rest| rest.split('}').next())
        .filter(|border| border.contains(accent) && border.contains("widths: 2;"))
        .map(|border| {
            // `outline: x y width height`, then the corners after a slash
            let outline = border.split("outline:").nth(1).unwrap();
            let outline = outline.split([';', '/']).next().unwrap();
            outline.split_whitespace().nth(2).unwrap().parse().unwrap()
        })
        .collect()
}

/// Goes through `window` with the Tab key until it comes round, and tells the stops where the ring
/// is not exactly one, or cannot all be seen, and the rows of the side bar whose ring is not inside them.
fn walk(
    window: &gtk::ApplicationWindow,
    context: &glib::MainContext,
    accent: &str,
    place: &str,
    wrong: &mut Vec<String>,
) -> Vec<String> {
    let mut stops: Vec<gtk::Widget> = Vec::new();
    let mut kinds = Vec::new();
    gtk::prelude::GtkWindowExt::set_focus(window, None::<&gtk::Widget>);
    for _ in 0..80 {
        window.emit_by_name::<()>("move-focus", &[&gtk::DirectionType::TabForward]);
        // what a key press does, and a signal sent by a test does not
        gtk::prelude::GtkWindowExt::set_focus_visible(window, true);
        let Some(at) = gtk::prelude::GtkWindowExt::focus(window) else {
            continue;
        };
        if stops.contains(&at) {
            break;
        }
        let kind = format!("{} {:?}", at.css_name(), at.css_classes());
        // a page that scrolls brings it into sight
        if let Some(page) = at.ancestor(gtk::Viewport::static_type()) {
            wait(context, 30, &format!("{place}: {kind} is in sight"), || {
                redraw(window.upcast_ref());
                let there = at.compute_bounds(&page).unwrap();
                there.y() >= 0.0 && there.y() + there.height() <= page.height() as f32
            });
        }
        // the same stop with the ring put away: what is left is not the ring
        let mut added = rings(window, context, accent);
        let shown = pixels(window, context);
        gtk::prelude::GtkWindowExt::set_focus_visible(window, false);
        let without = rings(window, context, accent);
        let hidden = pixels(window, context);
        gtk::prelude::GtkWindowExt::set_focus_visible(window, true);
        for width in &without {
            if let Some(found) = added.iter().position(|w| w == width) {
                added.remove(found);
            }
        }
        let side_bar = at.css_name() == "row"
            && at
                .parent()
                .is_some_and(|list| list.has_css_class("sidebar-pages"));
        if added.len() != 1 {
            let drawn = added.len();
            wrong.push(format!("{place}: {drawn} rings with the focus on {kind}"));
        } else if side_bar {
            // the whole row, its padding included, which `width()` leaves out
            let row = at.compute_bounds(window).unwrap().width();
            if added[0] > row {
                wrong.push(format!(
                    "{place}: the ring of a side bar row sticks out: {} on {row}",
                    added[0]
                ));
            }
        }
        // a whole ring two pixels wide changes about four times width plus height; a ring cut away
        // by the box around it leaves a line, or nothing
        let changed = shown
            .as_chunks::<4>()
            .0
            .iter()
            .zip(hidden.as_chunks::<4>().0)
            .filter(|(a, b)| a != b)
            .count();
        let bounds = at.compute_bounds(window).unwrap();
        let least = (3.0 * (bounds.width() + bounds.height())) as usize;
        if changed < least {
            wrong.push(format!(
                "{place}: the ring of {kind} is cut: {changed} points of at least {least}"
            ));
        }
        if side_bar {
            kinds.push("side bar row".into());
        }
        kinds.push(kind);
        stops.push(at);
    }
    kinds
}

#[test]
fn the_ring_is_only_around_what_has_the_focus() {
    setup();
    let broadway = Broadway::start(79);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    // the theme of GTK fades its outlines in, at the pace of a display nobody looks at: read them
    // as they end
    let still = gtk::CssProvider::new();
    still.load_from_string("* { transition: none; }");
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().unwrap(),
        &still,
        gtk::STYLE_PROVIDER_PRIORITY_USER,
    );
    let context = glib::MainContext::default();
    let home = temp();
    let mut wrong = Vec::new();

    for (dark, reduce_motion) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut look = Look::new(dark);
        look.reduce_motion = reduce_motion;
        let (r, g, b) = look.palette().accent;
        let accent = format!("rgb({r},{g},{b})");

        let (sink, _) = sink();
        let player = Player::new(sink).unwrap();
        player.set_settings_home(home.path().to_path_buf());
        player.set_device_lister(|| {
            vec![onda_exclusivo::Listed {
                name: "test_dac".into(),
                label: "DAC".into(),
                kind: Some(onda_exclusivo::Kind::Usb),
            }]
        });
        player.append(
            (0..3)
                .map(|at| Track::from_path(&std::path::PathBuf::from(format!("/music/{at}.flac"))))
                .collect(),
        );
        let ui = Ui::new(&app, &player, &look);
        ui.bar.freeze();
        ui.window.set_default_size(1280, 800);
        ui.window.present();
        // two albums, for the cards
        let songs = (0..2).map(|at| Kept {
            id: (at, 0),
            added: at,
            song: Song {
                sound: format!("/music/{at}/1.flac").into(),
                title: format!("Song {at}"),
                album: format!("Album {at}"),
                ..Song::default()
            },
        });
        ui.biblioteca.show(songs.collect());
        pump(&context, 500);

        for (page, name) in [
            (Page::Fila, "Fila"),
            (Page::Biblioteca, "Biblioteca"),
            (Page::Settings, "Configurações"),
            (Page::Agora, "Agora"),
        ] {
            ui.show(page);
            if page == Page::Biblioteca {
                albums(ui.window.upcast_ref())
                    .expect("the button of the albums")
                    .emit_clicked();
            }
            pump(&context, 700);
            let place = format!("{name}, dark {dark}, reduce motion {reduce_motion}");
            let stops = walk(&ui.window, &context, &accent, &place, &mut wrong);
            // the walk went where it says: the bar on every page, and each page's own things
            let reached = |what: &str| stops.iter().any(|kind| kind.contains(what));
            assert!(reached("ctl-tocar"), "{place}: {stops:?}");
            // "Reproduzindo agora" has no side bar
            assert!(
                matches!(page, Page::Agora) || reached("side bar row"),
                "{place}: {stops:?}"
            );
            match page {
                Page::Biblioteca => assert!(reached("child"), "{place}: {stops:?}"),
                Page::Fila => assert!(reached("row") && reached("pilula"), "{place}: {stops:?}"),
                Page::Settings => {
                    assert!(reached("checkbutton") || reached("switch"), "{place}: {stops:?}")
                }
                _ => {}
            }
        }
        ui.window.destroy();
        pump(&context, 200);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
