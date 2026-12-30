//! The Accessibility setting for larger text (1.25 and 1.5): the window stays usable. What a test can
//! show of that, on a private display: the text really grows, no control is cut or clipped by the window,
//! no control's words are shortened with dots, the bar takes two rows when its three groups no longer
//! fit, and a narrow window works. How it looks is in the pictures (`pictures_text_and_messages.rs`).

mod common;
mod widgets;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    indexer::Report,
    library::{Kept, Problem, Song},
    look::Look,
    ui::{Page, Ui},
};
use onda_exclusivo::{Kind, Listed};
use widgets::*;

fn look(scale: f64) -> Look {
    let mut look = Look::new(true);
    look.text_scale = scale;
    look
}

/// What is wrong with the window now: a control that does not get the room it asks for, one that
/// sticks out of the window, one whose words are cut with dots. The Fila's rows scroll, so they are
/// left out; the window's own title bar is the toolkit's.
fn problems(ui: &Ui) -> Vec<String> {
    let mut found = Vec::new();
    let (width, height) = (ui.window.width() as f32, ui.window.height() as f32);
    for widget in all_widgets(&ui.window) {
        if !widget.is_mapped()
            || widget.width() == 0
            || widget.ancestor(gtk::HeaderBar::static_type()).is_some()
            || widget.ancestor(gtk::ScrolledWindow::static_type()).is_some()
        {
            continue;
        }
        let in_button = widget.ancestor(gtk::Button::static_type()).is_some();
        let is_control = widget.is::<gtk::Button>() || widget.is::<gtk::Scale>();
        let is_words = widget
            .downcast_ref::<gtk::Label>()
            .is_some_and(|label| label.ellipsize() == gtk::pango::EllipsizeMode::None);
        if !(is_control || is_words || in_button) {
            continue;
        }
        let name = format!(
            "{} {:?} {:?}",
            widget.type_().name(),
            widget.css_classes(),
            widget.tooltip_text()
        );
        // what measuring says includes the widget's own margins, which the box does not
        let (min_width, ..) = widget.measure(gtk::Orientation::Horizontal, -1);
        let min_width = min_width - widget.margin_start() - widget.margin_end();
        // the box of the widget, borders and padding included, as the window gives it
        let Some(bounds) = widget.compute_bounds(&ui.window) else {
            continue;
        };
        let (min_height, ..) = widget.measure(
            gtk::Orientation::Vertical,
            bounds.width().round() as i32 + widget.margin_start() + widget.margin_end(),
        );
        let min_height = min_height - widget.margin_top() - widget.margin_bottom();
        if bounds.width().round() < min_width as f32 || bounds.height().round() < min_height as f32 {
            found.push(format!(
                "{name}: gets {}x{}, needs {min_width}x{min_height}",
                bounds.width(),
                bounds.height()
            ));
        }
        if bounds.x() < -1.0
            || bounds.y() < -1.0
            || bounds.x() + bounds.width() > width + 1.0
            || bounds.y() + bounds.height() > height + 1.0
        {
            found.push(format!(
                "{name}: sticks out of the window: {bounds:?} in {width}x{height}"
            ));
        }
        // the title and artist of the bar give way first when the bar is narrow: dots are how they do it
        if let Some(label) = widget.downcast_ref::<gtk::Label>()
            && label.layout().is_ellipsized()
            && !label.has_css_class("barra-titulo")
            && !label.has_css_class("barra-artista")
        {
            found.push(format!("{name}: its words are cut: {}", label.text()));
        }
    }
    found
}

/// What is wrong with the settings page: it scrolls, so `problems` leaves it out. Here: a control or a
/// line of words that sticks out at the right of the page (it never scrolls sideways), one whose words
/// are cut with dots, and one that does not get the height its words need.
fn settings_problems(ui: &Ui) -> Vec<String> {
    let mut found = Vec::new();
    let page = ui.settings.root.clone();
    let width = page.width() as f32;
    for widget in all_widgets(&ui.window) {
        if !widget.is_ancestor(&page)
            || !widget.is_mapped()
            || widget.width() == 0
            || !(widget.is::<gtk::Label>() || widget.is::<gtk::Switch>() || widget.is::<gtk::CheckButton>())
        {
            continue;
        }
        let name = format!("{} {:?}", widget.type_().name(), widget.css_classes());
        let Some(bounds) = widget.compute_bounds(&page) else {
            continue;
        };
        if bounds.x() < -1.0 || bounds.x() + bounds.width() > width + 1.0 {
            found.push(format!("{name}: sticks out of the page: {bounds:?} in {width}"));
        }
        if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            if label.layout().is_ellipsized() {
                found.push(format!("{name}: its words are cut: {}", label.text()));
            }
            let (needs, ..) = widget.measure(gtk::Orientation::Vertical, bounds.width().round() as i32);
            if bounds.height().round() < needs as f32 {
                found.push(format!("{name}: gets {} high, needs {needs}", bounds.height()));
            }
        }
    }
    found
}

fn devices() -> Vec<Listed> {
    vec![
        Listed {
            name: "hw:CARD=Example,DEV=0".into(),
            label: "DAC USB de exemplo".into(),
            kind: Some(Kind::Usb),
        },
        Listed {
            name: "hw:CARD=Desk,DEV=0".into(),
            label: "Conversor de mesa de exemplo com um nome bem comprido, para a linha quebrar".into(),
            kind: Some(Kind::Usb),
        },
        Listed {
            name: "hw:CARD=Board,DEV=0".into(),
            label: "Saída do fone da placa de exemplo".into(),
            kind: None,
        },
    ]
}

fn library_songs() -> Vec<Kept> {
    let song = |at: i64| Kept {
        id: (at, 0),
        added: at,
        song: Song {
            sound: format!("/nowhere/{at}.flac").into(),
            title: format!("Faixa {at}"),
            ..Song::default()
        },
    };
    (0..30).map(song).collect()
}

#[test]
fn larger_text_leaves_the_window_usable() {
    setup();
    let broadway = Broadway::start(71);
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

    let mut summary = Vec::new();
    let mut text_heights = Vec::new();
    for scale in [1.0, 1.25, 1.5] {
        // in a window of its own: the private display ends itself now and then in one that goes on to the settings
        let ui = Ui::new(&app, &player_with_songs(6), &look(scale));
        ui.bar.freeze();
        ui.window.set_default_size(1000, 700);
        ui.window.present();
        // a window too narrow for its words opens folded: one that folds later was already made higher than a low screen
        let least = || ui.window.measure(gtk::Orientation::Vertical, 1000).0;
        let opens = (least(), ui.is_folded());
        pump(&context, 700);
        assert_eq!(opens, (least(), ui.is_folded()), "scale {scale}, as it opens");
        assert!(
            ui.window.height() <= 768 - 48,
            "scale {scale}: {} high",
            ui.window.height()
        );
        // whatever is said over the Fila, the window still fits a low screen, and nothing is cut
        let mut heights = Vec::new();
        let endless = "um título sem fim ".repeat(500);
        let left_out = |lines| vec!["Não toca: Exemplo"; lines].join("\n");
        let failure = "Não toca: Outro";
        // what an opening left out, what a late one did, a failure, and the lines of it all
        for (first, late, failure, lines) in [
            (String::new(), String::new(), "", 0),
            (left_out(1), String::new(), "", 1),
            (left_out(4), left_out(3), failure, 8),
            // too much for the notice: it scrolls
            (left_out(7), left_out(7), failure, 15),
            (endless, String::new(), "", 0),
        ] {
            ui.fila.say_left_out(&first);
            ui.fila.say_left_out_too(&late);
            ui.fila.say(failure);
            let said = ui.fila.notice_text();
            pump(&context, 300);
            // 768 points less a panel
            assert!(
                least() <= 768 - 48,
                "scale {scale}, {lines} lines: {} high",
                least()
            );
            heights.push(least());
            if said.is_empty() {
                continue;
            }
            let text = all_widgets(&ui.window)
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                .find(|label| label.is_mapped() && label.text() == said)
                .unwrap();
            // the private display may draw it some turns later
            wait(&context, 10, "the message has the height of its words", || {
                text.height() >= text.layout().pixel_size().1
            });
            assert!(!text.layout().is_ellipsized(), "scale {scale}, {lines} lines");
            if said.len() < 1000 {
                assert_eq!(text.layout().line_count(), lines, "scale {scale}");
            }
        }
        summary.push(format!("scale {scale}, least heights: {heights:?}"));
        ui.window.destroy();
        pump(&context, 300);

        // as the program opens, in the size it really has: the least height counts before the display gives it another
        let ui = Ui::new(&app, &player_with_songs(6), &look(scale));
        ui.bar.freeze();
        let (width, _) = ui.window.default_size();
        assert_eq!(width, 1280, "the size the program opens with");
        ui.window.present();
        assert!(!ui.is_folded(), "scale {scale}: wide enough for the side bar");
        let opens = ui.window.measure(gtk::Orientation::Vertical, width).0;
        summary.push(format!(
            "scale {scale}, as the program opens: least height {opens}"
        ));
        assert!(
            opens <= 768 - 48,
            "scale {scale}, as the program opens: {opens} high"
        );
        // and folded, the side bar is as wide as one icon whatever the size of the text
        ui.fold(true);
        pump(&context, 500);
        let side = all_widgets(&ui.window)
            .into_iter()
            .find(|one| one.has_css_class("sidebar"))
            .unwrap();
        assert_eq!(side.width(), 50, "scale {scale}: the folded side bar");
        ui.window.destroy();
        pump(&context, 300);

        // the two messages of the library at once, the first with the longest reason it can have
        let ui = Ui::new(&app, &player_with_songs(6), &look(scale));
        ui.bar.freeze();
        ui.window.set_default_size(1000, 700);
        ui.window.present();
        ui.show(Page::Biblioteca);
        ui.biblioteca.show(library_songs());
        pump(&context, 700);
        ui.biblioteca.tell(Report {
            problem: Some(Problem::Damaged("/nowhere/a.db".into())),
            ..Report::default()
        });
        ui.biblioteca.say_replaced();
        for width in [1000, 420] {
            if width == 420 {
                narrow_to(&ui.window, &context, 420);
            }
            pump(&context, 700);
            let height = ui.window.measure(gtk::Orientation::Vertical, width).0;
            summary.push(format!(
                "scale {scale}, library, {width} wide: least height {height}"
            ));
            assert!(
                height <= 768 - 48,
                "scale {scale}, library, {width} wide: {height}"
            );
            let on_library = problems(&ui);
            assert!(
                on_library.is_empty(),
                "scale {scale}, library, {width}: {on_library:#?}"
            );
        }
        ui.window.destroy();
        pump(&context, 300);

        // a fresh window for each: the display's frame clock stops after many changes in one
        let player = player_with_songs(6);
        let ui = Ui::new(&app, &player, &look(scale));
        ui.bar.freeze();
        ui.window.set_default_size(1000, 700);
        ui.window.present();
        pump(&context, 700);
        ui.bar.show_position(Some(83_000_000_000), Some(245_000_000_000));
        ui.fila
            .say("2 arquivos ficaram de fora:\ncover.jpg (não é som)\nletra.txt (não é som)");
        pump(&context, 700);
        text_heights.push(ui.bar.title.layout().pixel_size().1 + ui.bar.artist.layout().pixel_size().1);

        // the usual width: the transport is at the bar's centre, and everything is where a person can reach it
        assert_centred(&ui.bar, &format!("scale {scale}, usual width"));
        for (name, widget) in [
            ("play", ui.bar.play.upcast_ref::<gtk::Widget>()),
            ("previous", ui.bar.previous.upcast_ref()),
            ("next", ui.bar.next.upcast_ref()),
            ("position", ui.bar.position.upcast_ref()),
            ("volume", ui.bar.volume.upcast_ref()),
            ("repeat", ui.bar.repeat.upcast_ref()),
            ("back 10 s", ui.bar.back.upcast_ref()),
            ("forward 10 s", ui.bar.forward.upcast_ref()),
            ("shuffle", ui.bar.shuffle.upcast_ref()),
            ("full screen", ui.bar.fullscreen.upcast_ref()),
            ("small window", ui.bar.mini.upcast_ref()),
            ("open files", ui.fila.open_files.upcast_ref()),
            ("open folder", ui.fila.open_folder.upcast_ref()),
        ] {
            assert!(widget.is_mapped(), "scale {scale}: {name} is on the screen");
        }
        let at_1000 = problems(&ui);
        summary.push(format!("scale {scale}, 1000 wide: problems: {at_1000:?}"));
        assert!(at_1000.is_empty(), "scale {scale} at 1000: {at_1000:#?}");

        // the side bar open (it folds by itself at this width with larger text, and a person can open it)
        let was_folded = ui.is_folded();
        if was_folded {
            ui.fold(false);
            pump(&context, 700);
        }
        let open = problems(&ui);
        summary.push(format!(
            "scale {scale}, 1000 wide, side bar open: problems: {open:?}"
        ));
        assert!(open.is_empty(), "scale {scale} at 1000, side bar open: {open:#?}");
        ui.fold(was_folded);
        pump(&context, 500);

        // the settings page, with the long device chosen so that the longest lines show
        let home = temp();
        player.set_settings_home(home.path().to_path_buf());
        player.set_device_lister(devices);
        player.choose_device("hw:CARD=Desk,DEV=0").unwrap();
        ui.show(Page::Settings);
        pump(&context, 700);
        let on_settings = problems(&ui);
        assert!(
            on_settings.is_empty(),
            "scale {scale}, settings: {on_settings:#?}"
        );
        let own = settings_problems(&ui);
        assert!(own.is_empty(), "scale {scale}, settings page: {own:#?}");
        let shown = all_widgets(&ui.window)
            .into_iter()
            .filter(|w| w.is_ancestor(&ui.settings.list) && w.is::<gtk::CheckButton>() && w.is_mapped())
            .count();
        assert_eq!(
            shown, 3,
            "scale {scale}: the three devices are on the page that was looked at"
        );
        assert!(
            ui.settings.dop.is_mapped() && ui.settings.dop.is_sensitive(),
            "scale {scale}: the switch is there"
        );

        // the page "Reproduzindo agora", with no stop at the Fila: the private display ends itself there now and then
        ui.show(Page::Agora);
        pump(&context, 700);
        let on_agora = problems(&ui);
        assert!(
            on_agora.is_empty(),
            "scale {scale}, Reproduzindo agora: {on_agora:#?}"
        );
        ui.show(Page::Fila);
        pump(&context, 500);

        // the narrow window: the side bar folded, the transport still at the centre, the volume there
        narrow_to(&ui.window, &context, 600);
        pump(&context, 700);
        assert_centred(&ui.bar, &format!("scale {scale}, narrow"));
        // the side bar folds below 760 wide, times the size of the text
        assert!(
            ui.is_folded(),
            "scale {scale}: the side bar folds in a narrow window ({} wide)",
            ui.window.width()
        );
        assert!(
            (ui.bar.volume.is_mapped() || ui.bar.volume_button.is_mapped()) && ui.bar.mini.is_mapped(),
            "scale {scale}: nothing of the bar vanishes"
        );
        let narrow = problems(&ui);
        summary.push(format!(
            "scale {scale}, narrow: the window is {} wide (its least is {}), problems: {narrow:?}",
            ui.window.width(),
            ui.window.measure(gtk::Orientation::Horizontal, -1).0
        ));
        assert!(narrow.is_empty(), "scale {scale} narrow: {narrow:#?}");
        // and the settings page in the narrow window
        ui.show(Page::Settings);
        pump(&context, 700);
        let narrow_settings = settings_problems(&ui);
        assert!(
            narrow_settings.is_empty(),
            "scale {scale}, settings, narrow: {narrow_settings:#?}"
        );
        ui.show(Page::Fila);
        pump(&context, 300);
        // and the keyboard still goes through the controls of the bar
        GtkWindowExt::set_focus(&ui.window, None::<&gtk::Widget>);
        let mut reached = Vec::new();
        for _ in 0..60 {
            ui.window.child_focus(gtk::DirectionType::TabForward);
            if let Some(focus) = GtkWindowExt::focus(&ui.window) {
                reached.push(focus);
            }
        }
        // the volume is the slider, or its button when the bar has no room for the slider
        let volume = if ui.bar.volume_button.is_visible() {
            ui.bar.volume_button.upcast_ref::<gtk::Widget>()
        } else {
            ui.bar.volume.upcast_ref()
        };
        for (name, widget) in [
            ("play", ui.bar.play.upcast_ref::<gtk::Widget>()),
            ("volume", volume),
            ("open files", ui.fila.open_files.upcast_ref()),
        ] {
            assert!(
                reached
                    .iter()
                    .any(|w| w == widget || w.is_ancestor(widget) || widget.is_ancestor(w)),
                "scale {scale}: the keyboard does not reach {name}"
            );
        }
        ui.window.destroy();
        pump(&context, 300);
    }
    for line in &summary {
        eprintln!("{line}");
    }
    // the text really grows (the sum of two lines' heights, in pixels, at 1.0, 1.25 and 1.5)
    let heights = text_heights;
    assert!(
        heights[0] < heights[1] && heights[1] < heights[2],
        "the text grows with the setting: {heights:?}"
    );
}
