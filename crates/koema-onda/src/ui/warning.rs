//! The warning before the first time the sound goes straight to the device in a session: the level
//! is the device's own, the program's volume does nothing. The sound starts only after "Continuar".

use gtk::prelude::*;
use gtk4 as gtk;

use crate::i18n::gettext;

/// The window of the warning: modal over the main window, "Cancelar" the one that has the focus.
#[derive(Clone)]
pub struct Warning {
    pub window: gtk::Window,
    pub cancel: gtk::Button,
    pub go: gtk::Button,
}

impl Warning {
    pub fn new(parent: &gtk::Window) -> Warning {
        let window = gtk::Window::builder()
            .transient_for(parent)
            .modal(true)
            .resizable(false)
            .title(gettext("Antes de começar"))
            .build();
        // the window of the program, as the main one is: the desktop sees one program with two windows
        // (a window with no application is named after the executable)
        window.set_application(parent.application().as_ref());
        window.add_css_class("aviso-volume");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_top(24);
        content.set_margin_bottom(20);
        content.set_margin_start(24);
        content.set_margin_end(24);
        let heading = gtk::Label::new(Some(&gettext("O som vai sair no volume do próprio aparelho")));
        heading.add_css_class("section-title");
        heading.set_xalign(0.0);
        heading.set_wrap(true);
        let body = gtk::Label::new(Some(&gettext(
            "No modo exclusivo, o som vai direto para o aparelho, sem passar pelo volume do sistema. Se o aparelho tiver controle de volume, a barra do Onda passa a mexer nele; se não tiver, vale o volume que estiver no próprio aparelho. Confira o volume antes de continuar: alto demais, o som pode sair muito forte nos fones ou nas caixas.",
        )));
        body.set_wrap(true);
        body.set_xalign(0.0);
        body.set_max_width_chars(48);
        body.set_width_chars(48);
        let cancel = gtk::Button::with_label(&gettext("Cancelar"));
        let go = gtk::Button::with_label(&gettext("Continuar"));
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_halign(gtk::Align::End);
        buttons.set_margin_top(8);
        buttons.append(&cancel);
        buttons.append(&go);
        content.append(&heading);
        content.append(&body);
        content.append(&buttons);
        window.set_child(Some(&content));
        // the safe answer has the focus: Enter alone never starts the sound
        window.set_default_widget(Some(&cancel));
        GtkWindowExt::set_focus(&window, Some(&cancel));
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
        Warning { window, cancel, go }
    }
}
