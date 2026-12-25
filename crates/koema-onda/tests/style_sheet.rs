//! Every form of the style sheet, as the program hands it to GTK, is read by GTK without a
//! complaint.

mod common;

use std::{cell::RefCell, rc::Rc};

use common::*;
use gtk4 as gtk;
use koema_onda::look::{self, Look};

/// What GTK says of `css`, one line per complaint.
fn complaints(css: &str) -> Vec<String> {
    let provider = gtk::CssProvider::new();
    let said = Rc::new(RefCell::new(Vec::new()));
    let (heard, text) = (said.clone(), css.to_owned());
    provider.connect_parsing_error(move |_, section, error| {
        let line = section.start_location().lines();
        let rule = text.lines().nth(line).unwrap_or_default();
        heard
            .borrow_mut()
            .push(format!("line {}: {error}: {rule}", line + 1));
    });
    provider.load_from_string(css);
    said.take()
}

#[test]
fn gtk_reads_every_form_of_the_style_sheet() {
    setup();
    let broadway = Broadway::start(77);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    assert!(
        !complaints(".a { colour }").is_empty(),
        "GTK's complaints are heard"
    );

    let mut wrong = Vec::new();
    for dark in [true, false] {
        for high_contrast in [false, true] {
            for text_scale in [1.0, 1.25, 1.5] {
                for (motion_speed, reduce_motion, motion_off) in [
                    (1.0, false, false),
                    (2.0, false, false),
                    (1.0, true, false),
                    (1.0, false, true),
                ] {
                    let look = Look {
                        high_contrast,
                        text_scale,
                        motion_speed,
                        reduce_motion,
                        motion_off,
                        ..Look::new(dark)
                    };
                    let said = complaints(&look::css(&look));
                    if !said.is_empty() {
                        wrong.push(format!(
                            "dark {dark}, high contrast {high_contrast}, text {text_scale}, \
                             speed {motion_speed}, reduce {reduce_motion}, off {motion_off}:\n  {}",
                            said.join("\n  ")
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
