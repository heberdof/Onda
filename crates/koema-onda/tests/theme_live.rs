//! The window follows the appearance while it is open: the theme (light, dark, a theme file), the
//! text size and the contrast of the Accessibility settings, and the desktop's own light and dark, all
//! changed in the private configuration folder (or on the toolkit's settings) with the window open, and
//! the window changes without being closed. Onda reads no accent of its own: the accent is the
//! theme's, so it changes with the theme.

mod common;
mod widgets;

use std::path::Path;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::{DARK, DARK_HIGH_CONTRAST, LIGHT},
    ui::{Ui, current_look},
};
use widgets::*;

fn same(color: gtk::gdk::RGBA, rgb: (u8, u8, u8)) -> bool {
    let near = |a: f32, b: u8| (a * 255.0 - b as f32).abs() < 1.5;
    near(color.red(), rgb.0) && near(color.green(), rgb.1) && near(color.blue(), rgb.2)
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn the_window_follows_the_appearance_with_no_restart() {
    setup();
    let broadway = Broadway::start(72);
    broadway.use_in_this_process();
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    gtk::init().expect("GTK starts on the private display");
    assert_eq!(
        gtk::gdk::Display::default().unwrap().type_().name(),
        "GdkBroadwayDisplay"
    );
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    // the private configuration folder of the test binary: nothing of the person's
    let koema = glib::user_config_dir().join("koema");
    assert!(koema.starts_with(barrier_root()), "{koema:?}");
    assert!(!koema.exists(), "no settings of KoemaOS at the start");

    let player = player_with_songs(3);
    let ui = Ui::new(&app, &player, &current_look());
    ui.bar.freeze();
    ui.window.set_default_size(1000, 700);
    ui.window.present();
    pump(&context, 700);

    let has = |class: &str| ui.window.css_classes().iter().any(|c| c == class);
    let text_color = || ui.bar.title.color();
    let dimmed_color = || ui.bar.artist.color();
    let height = || ui.bar.title.layout().pixel_size().1;
    let until = |what: &str, mut done: Box<dyn FnMut() -> bool>| {
        wait(&context, 10, what, || {
            pump(&context, 100);
            done()
        })
    };

    // no settings: the desktop's own scheme, whichever it is; the window agrees with it
    let at_start_dark = has("escuro");
    assert_ne!(has("claro"), at_start_dark);
    assert!(same(
        text_color(),
        if at_start_dark { DARK.text } else { LIGHT.text }
    ));
    let normal_height = height();

    // to dark first, whatever the desktop said: the settings panel writes the theme (the folder did not
    // exist: it appears), and the window changes only if it follows
    write(&koema, "shell.toml", "theme = \"Koema Escuro\"\n");
    until(
        "the window turns dark",
        Box::new(|| has("escuro") && !has("claro")),
    );
    assert!(same(text_color(), DARK.text));
    // dark to light
    write(&koema, "shell.toml", "theme = \"Koema Claro\"\n");
    until(
        "the window turns light",
        Box::new(|| has("claro") && !has("escuro")),
    );
    assert!(same(text_color(), LIGHT.text), "the text is the light theme's");
    assert!(same(dimmed_color(), LIGHT.dimmed));
    // and back
    write(&koema, "shell.toml", "theme = \"Koema Escuro\"\n");
    until(
        "the window turns dark",
        Box::new(|| has("escuro") && !has("claro")),
    );
    assert!(same(text_color(), DARK.text), "the text is the dark theme's");
    assert!(same(dimmed_color(), DARK.dimmed));
    // a theme that is a file, which says its scheme
    write(
        &koema,
        "themes/dia.css",
        "/* a theme of the person's */\n* { -koema-color-scheme: light; }\n",
    );
    write(&koema, "shell.toml", "theme = \"dia.css\"\n");
    until("the theme file turns it light", Box::new(|| has("claro")));
    assert!(same(text_color(), LIGHT.text));
    write(&koema, "shell.toml", "theme = \"Koema Escuro\"\n");
    until("dark again", Box::new(|| has("escuro")));

    // the accessibility options: the text grows, the contrast rises, then they go back
    write(
        &koema,
        "appearance.toml",
        "[accessibility]\ntext_scale = 1.5\nhigh_contrast = true\n",
    );
    until("the text grows", Box::new(|| height() > normal_height));
    assert!(
        same(dimmed_color(), DARK_HIGH_CONTRAST.dimmed),
        "high contrast: the dimmed text is lighter"
    );
    let big_height = height();
    assert!(
        big_height >= normal_height * 14 / 10,
        "1.5 times the text: {normal_height} became {big_height}"
    );
    write(&koema, "appearance.toml", "[accessibility]\ntext_scale = 1.25\n");
    until("the text is 1.25", Box::new(|| height() < big_height));
    assert!(
        same(dimmed_color(), DARK.dimmed),
        "the contrast is back to normal"
    );
    write(&koema, "appearance.toml", "[accessibility]\ntext_scale = 1.0\n");
    until("the text is normal", Box::new(|| height() == normal_height));

    // the settings are the person's: Onda only read them
    assert_eq!(
        std::fs::read_to_string(koema.join("shell.toml")).unwrap(),
        "theme = \"Koema Escuro\"\n"
    );

    // with no theme in the settings the desktop decides, and it changes with the window open
    std::fs::remove_file(koema.join("shell.toml")).unwrap();
    std::fs::remove_file(koema.join("appearance.toml")).unwrap();
    let settings = gtk::Settings::default().unwrap();
    settings.set_gtk_interface_color_scheme(gtk::InterfaceColorScheme::Light);
    until(
        "the desktop is light and so is the window",
        Box::new(|| has("claro")),
    );
    assert!(same(text_color(), LIGHT.text));
    settings.set_gtk_interface_color_scheme(gtk::InterfaceColorScheme::Dark);
    until(
        "the desktop is dark and so is the window",
        Box::new(|| has("escuro")),
    );
    assert!(same(text_color(), DARK.text));

    // a closed window lets go: changes after it do not touch it nor break the program
    ui.window.destroy();
    pump(&context, 300);
    let classes = ui.window.css_classes();
    assert!(classes.iter().any(|c| c == "escuro"));
    write(&koema, "shell.toml", "theme = \"Koema Claro\"\n");
    pump(&context, 500);
    settings.set_gtk_interface_color_scheme(gtk::InterfaceColorScheme::Light);
    pump(&context, 500);
    assert_eq!(
        ui.window.css_classes(),
        classes,
        "the closed window did not follow what changed after it"
    );
}
