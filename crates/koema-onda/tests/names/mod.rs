//! What a screen reader would be told, read from what the toolkit keeps of each widget's accessible
//! properties. GTK's own test accessibility backend stores them (the program has no AT-SPI under the
//! private display used here: the backend of the real desktop is not exercised, and Orca is not run).
#![allow(dead_code)]

use std::ffi::{CString, c_char, c_int};

use gtk::prelude::*;
use gtk4 as gtk;

use crate::widgets::all_widgets;

const LABEL: c_int = gtk::ffi::GTK_ACCESSIBLE_PROPERTY_LABEL;

/// Whether the widget's accessible label is exactly `expected`.
pub fn has_label(widget: &impl IsA<gtk::Widget>, expected: &str) -> bool {
    has_text(widget, LABEL, expected)
}

/// Whether the widget's accessible description is exactly `expected`.
pub fn has_description(widget: &impl IsA<gtk::Widget>, expected: &str) -> bool {
    has_text(widget, gtk::ffi::GTK_ACCESSIBLE_PROPERTY_DESCRIPTION, expected)
}

/// Whether the widget's accessible value text (what a screen reader says of a slider) is `expected`.
pub fn has_value_text(widget: &impl IsA<gtk::Widget>, expected: &str) -> bool {
    has_text(widget, gtk::ffi::GTK_ACCESSIBLE_PROPERTY_VALUE_TEXT, expected)
}

fn has_text(widget: &impl IsA<gtk::Widget>, property: c_int, expected: &str) -> bool {
    let text = CString::new(expected).unwrap();
    let accessible = widget.upcast_ref::<gtk::Widget>().as_ptr() as *mut gtk::ffi::GtkAccessible;
    // SAFETY: a live widget is a GtkAccessible; the property takes one string, and the answer is
    // NULL when the property holds it, else a message the caller frees.
    unsafe {
        let answer: *mut c_char =
            gtk::ffi::gtk_test_accessible_check_property(accessible, property, text.as_ptr());
        if answer.is_null() {
            true
        } else {
            glib::ffi::g_free(answer as *mut _);
            false
        }
    }
}

/// Whether the widget is kept from the screen reader: its role says it is only there to be seen.
pub fn is_presentation(widget: &impl IsA<gtk::Widget>) -> bool {
    let accessible = widget.upcast_ref::<gtk::Widget>().as_ptr() as *mut gtk::ffi::GtkAccessible;
    // SAFETY: as above.
    unsafe {
        gtk::ffi::gtk_test_accessible_has_role(accessible, gtk::ffi::GTK_ACCESSIBLE_ROLE_PRESENTATION) != 0
    }
}

/// Whether a screen reader is told that the widget can be selected: that it is, or that it is not.
pub fn is_selectable(widget: &impl IsA<gtk::Widget>) -> bool {
    let accessible = widget.upcast_ref::<gtk::Widget>().as_ptr() as *mut gtk::ffi::GtkAccessible;
    // SAFETY: as above.
    unsafe {
        gtk::ffi::gtk_test_accessible_has_state(accessible, gtk::ffi::GTK_ACCESSIBLE_STATE_SELECTED) != 0
    }
}

/// Whether the widget has any accessible label at all.
pub fn is_labelled(widget: &impl IsA<gtk::Widget>) -> bool {
    let accessible = widget.upcast_ref::<gtk::Widget>().as_ptr() as *mut gtk::ffi::GtkAccessible;
    // SAFETY: as above.
    unsafe { gtk::ffi::gtk_test_accessible_has_property(accessible, LABEL) != 0 }
}

/// The words a widget gets from what is inside it (a button's label, the labels in its content).
fn words_inside(widget: &gtk::Widget) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![widget.clone()];
    while let Some(next) = stack.pop() {
        if let Some(label) = next.downcast_ref::<gtk::Label>() {
            found.push(label.text().to_string());
        }
        let mut child = next.first_child();
        while let Some(c) = child {
            stack.push(c.clone());
            child = c.next_sibling();
        }
    }
    found.retain(|text| !text.trim().is_empty());
    found
}

/// The controls of a window that have no name: no label of their own and no words inside. The
/// window's own title bar is the toolkit's and is not looked at.
pub fn nameless(window: &gtk::ApplicationWindow) -> Vec<String> {
    let mut found = Vec::new();
    for widget in all_widgets(window) {
        if !widget.is_mapped() || widget.ancestor(gtk::HeaderBar::static_type()).is_some() {
            continue;
        }
        let is_control = widget.is::<gtk::Button>()
            || widget.is::<gtk::Scale>()
            || widget.is::<gtk::ListBoxRow>()
            || widget.is::<gtk::ListBox>()
            || widget.is::<gtk::ListView>()
            || widget.is::<gtk::ScrolledWindow>()
            || widget.is::<gtk::Switch>()
            || widget.is::<gtk::CheckButton>()
            || widget.is::<gtk::Entry>()
            || (widget.is_focusable() && !widget.is::<gtk::Label>() && !widget.is::<gtk::Window>());
        if is_control && !is_labelled(&widget) && words_inside(&widget).is_empty() {
            found.push(format!(
                "{} {:?} tip {:?} inside {:?}",
                widget.type_().name(),
                widget.css_classes(),
                widget.tooltip_text(),
                widget.parent().map(|p| p.type_().name())
            ));
        }
    }
    found
}
