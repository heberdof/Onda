//! The button of the small window: Onda's own symbolic icon (a small window inside a big one), painted by
//! the colour of the theme in both themes and never red, and the application id of the small window.
//! On the private display; no sound leaves the process. One test function: one display.

mod common;
mod widgets;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    ui::{APP_ID, MINI_APP_ID, Ui, set_wayland_app_id},
};
use widgets::{all_widgets, pictures_dir, player_with_songs};

/// The pixels of a widget as the toolkit draws them: BGRA, premultiplied, row after row.
fn pixels(widget: &gtk::Widget, context: &glib::MainContext) -> (Vec<u8>, usize, usize) {
    let (width, height) = (widget.width(), widget.height());
    // the first frame of a window may not be drawn yet: ask again a few times
    let mut node = None;
    for _ in 0..10 {
        let snapshot = gtk::Snapshot::new();
        gtk::WidgetPaintable::new(Some(widget)).snapshot(
            snapshot.upcast_ref::<gtk::gdk::Snapshot>(),
            f64::from(width),
            f64::from(height),
        );
        node = snapshot.to_node();
        if node.is_some() {
            break;
        }
        pump(context, 300);
    }
    let node = node.expect("the widget drew something");
    let renderer = gtk::gsk::CairoRenderer::new();
    renderer.realize(None::<&gtk::gdk::Surface>).unwrap();
    let texture = renderer.render_texture(
        &node,
        Some(&gtk::graphene::Rect::new(0.0, 0.0, width as f32, height as f32)),
    );
    renderer.unrealize();
    let (width, height) = (width as usize, height as usize);
    let mut data = vec![0u8; width * height * 4];
    texture.download(&mut data, width * 4);
    (data, width, height)
}

/// A picture of the widget (drawn over the colour the theme gives the bar), `factor` times its size.
fn enlarge(widget: &gtk::Widget, factor: f32, path: &std::path::Path, context: &glib::MainContext) {
    let (width, height) = (widget.width() as f32, widget.height() as f32);
    let mut node = None;
    for _ in 0..10 {
        let snapshot = gtk::Snapshot::new();
        snapshot.scale(factor, factor);
        gtk::WidgetPaintable::new(Some(widget)).snapshot(
            snapshot.upcast_ref::<gtk::gdk::Snapshot>(),
            f64::from(width),
            f64::from(height),
        );
        node = snapshot.to_node();
        if node.is_some() {
            break;
        }
        pump(context, 300);
    }
    let node = node.expect("the widget drew something");
    let renderer = gtk::gsk::CairoRenderer::new();
    renderer.realize(None::<&gtk::gdk::Surface>).unwrap();
    let texture = renderer.render_texture(
        &node,
        Some(&gtk::graphene::Rect::new(
            0.0,
            0.0,
            width * factor,
            height * factor,
        )),
    );
    renderer.unrealize();
    texture.save_to_png(path).unwrap();
}

#[test]
fn the_button_of_the_small_window_has_its_own_icon_in_the_theme_colour_and_the_window_its_own_id() {
    setup();
    let broadway = Broadway::start(93);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();

    let mut colours = Vec::new();
    for dark in [true, false] {
        let player = player_with_songs(2);
        let ui = Ui::new(&app, &player, &Look::new(dark));
        ui.window.set_default_size(1100, 700);
        ui.window.present();
        pump(&context, 700);
        let display = gtk::prelude::WidgetExt::display(&ui.window);
        assert!(
            gtk::IconTheme::for_display(&display).has_icon("org.koema.Onda.MiniPlayer-symbolic"),
            "the theme finds the icon the program ships"
        );
        let page = "org.koema.Onda.Biblioteca-symbolic";
        assert!(gtk::IconTheme::for_display(&display).has_icon(page));
        assert!(all_widgets(&ui.window).into_iter().any(|widget| {
            let image = widget.downcast::<gtk::Image>().ok();
            image.is_some_and(|image| image.icon_name().as_deref() == Some(page))
        }));
        ui.bar.mini.set_sensitive(true);
        pump(&context, 300);
        let wanted = ui.bar.mini.color();
        let (data, width, height) = pixels(ui.bar.mini.upcast_ref(), &context);
        let near = |got: u8, want: f32| (f32::from(got) - want * 255.0).abs() <= 14.0;
        let (mut solid, mut red, mut painted) = (0, 0, 0);
        for pixel in data.chunks_exact(4) {
            let (b, g, r, a) = (pixel[0], pixel[1], pixel[2], pixel[3]);
            if a > 0 {
                painted += 1;
            }
            if a == 255 && near(r, wanted.red()) && near(g, wanted.green()) && near(b, wanted.blue()) {
                solid += 1;
            }
            if a == 255 && r > g.saturating_add(60) && r > b.saturating_add(60) {
                red += 1;
            }
        }
        eprintln!(
            "dark {dark}: {width}x{height}, colour {:?}, painted {painted}, in the theme colour {solid}, red {red}",
            (wanted.red(), wanted.green(), wanted.blue())
        );
        assert!(
            solid >= 20,
            "dark {dark}: the icon is drawn in the colour of the text ({solid} pixels)"
        );
        assert_eq!(red, 0, "dark {dark}: nothing of the icon is red");
        colours.push((wanted.red(), wanted.green(), wanted.blue()));

        // a picture of the button among the others, enlarged, for whoever judges the drawing
        let out = pictures_dir();
        std::fs::create_dir_all(&out).unwrap();
        let group = ui.bar.mini.parent().expect("the button is among the others");
        enlarge(
            group.upcast_ref(),
            5.0,
            &out.join(format!(
                "onda-botao-janela-pequena-{}.png",
                if dark { "escuro" } else { "claro" }
            )),
            &context,
        );

        // the application id of the small window: its own; the big window stays as it was
        assert_eq!(MINI_APP_ID, "org.koema.Onda.MiniPlayer");
        assert_eq!(APP_ID, "org.koema.Onda");
        ui.enter_mini();
        pump(&context, 600);
        assert!(ui.mini.window.is_visible());
        // this display is not Wayland: nothing is set, and nothing fails
        assert!(!set_wayland_app_id(&ui.mini.window));
        ui.leave_mini();
        ui.mini.window.destroy();
        ui.window.destroy();
        pump(&context, 300);
    }
    assert_ne!(
        colours[0], colours[1],
        "the icon follows the theme: another colour in the other theme"
    );
}
