//! The question about the tracks of a Fila that the device of the exclusive mode does not take. It is
//! asked once for the Fila, when the first of them has its turn: "Pular estas" or "Tocar estas pelo
//! modo compartilhado". The answer holds for the Fila until it is cleared.

use gtk::prelude::*;
use gtk4 as gtk;

use crate::{
    i18n::{fill, gettext, ngettext},
    player::Question,
};

/// The window of the question: modal over the main window, "Pular estas" the one that has the focus
/// (it changes nothing: the tracks stay marked and nothing is played in another mode).
#[derive(Clone)]
pub struct Asking {
    pub window: gtk::Window,
    pub skip: gtk::Button,
    pub shared: gtk::Button,
}

impl Asking {
    pub fn new(parent: &gtk::Window, question: &Question) -> Asking {
        let window = gtk::Window::builder()
            .transient_for(parent)
            .modal(true)
            .resizable(false)
            .title(gettext("Faixas que o aparelho não aceita"))
            .build();
        // the window of the program, as the main one is: the desktop sees one program with two windows
        window.set_application(parent.application().as_ref());
        window.add_css_class("aviso-formato");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_top(24);
        content.set_margin_bottom(20);
        content.set_margin_start(24);
        content.set_margin_end(24);
        let text = |words: String| {
            let label = gtk::Label::new(Some(&words));
            label.set_wrap(true);
            label.set_xalign(0.0);
            label.set_max_width_chars(52);
            label.set_width_chars(52);
            label
        };
        let heading = fill(
            ngettext(
                "O aparelho não aceita {} faixa desta Fila no modo exclusivo",
                "O aparelho não aceita {} faixas desta Fila no modo exclusivo",
                question.count as u32,
            ),
            &[&question.count.to_string()],
        );
        let heading = text(heading);
        heading.add_css_class("section-title");
        let first = match question.artist.is_empty() {
            true => question.title.clone(),
            false => fill(gettext("{} · {}"), &[&question.title, &question.artist]),
        };
        let first = text(first);
        first.add_css_class("faixa-titulo");
        let well = gtk::Grid::builder().column_spacing(32).row_spacing(4).build();
        well.add_css_class("sheet-well");
        for (column, (name, value)) in [
            (gettext("A primeira tem"), &question.has),
            (gettext("O aparelho aceita"), &question.accepts),
        ]
        .into_iter()
        .enumerate()
        {
            let name = gtk::Label::builder().label(&name).xalign(0.0).build();
            name.add_css_class("sheet-label");
            let value = gtk::Label::builder().label(value).xalign(0.0).wrap(true).build();
            well.attach(&name, column as i32, 0, 1, 1);
            well.attach(&value, column as i32, 1, 1, 1);
        }
        let only_this_fila = text(gettext("Esta resposta vale só para esta Fila."));
        only_this_fila.add_css_class("sheet-warning");
        let skip = gtk::Button::with_label(&gettext("Pular estas"));
        let shared = gtk::Button::with_label(&gettext("Tocar estas pelo modo compartilhado"));
        shared.add_css_class("primary");
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_halign(gtk::Align::End);
        buttons.set_margin_top(8);
        buttons.append(&skip);
        buttons.append(&shared);
        content.append(&heading);
        content.append(&text(gettext(
            "No modo exclusivo o Onda não converte nada sozinho. As faixas estão marcadas na Fila; a primeira é esta:",
        )));
        content.append(&first);
        content.append(&well);
        content.append(&text(gettext(
            "Pelo modo compartilhado, o sinal do modo exclusivo apaga em cada uma delas e o som passa pela mistura do sistema.",
        )));
        content.append(&only_this_fila);
        content.append(&buttons);
        window.set_child(Some(&content));
        // the screen reader says the question first, then finds the answers by their words
        window.update_property(&[gtk::accessible::Property::Label(&gettext(
            "Pergunta: o que fazer com as faixas que o aparelho não aceita",
        ))]);
        // the safe answer has the focus: Enter alone never sends a track to another mode
        window.set_default_widget(Some(&skip));
        GtkWindowExt::set_focus(&window, Some(&skip));
        // a desktop may raise the main window over its modal child when the person clicks on it, and the
        // question would be hidden behind it: the main window being active again brings it back in front
        let behind = parent.connect_is_active_notify({
            let window = window.downgrade();
            move |parent| {
                if let Some(window) = window.upgrade()
                    && parent.is_active()
                    && window.is_visible()
                {
                    window.present();
                }
            }
        });
        let parent = parent.clone();
        let behind = std::cell::RefCell::new(Some(behind));
        window.connect_destroy(move |_| {
            if let Some(id) = behind.borrow_mut().take() {
                parent.disconnect(id);
            }
        });
        Asking { window, skip, shared }
    }
}
