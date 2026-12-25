//! Turning the animation off takes away the transitions of the style sheet and nothing else.

mod common;

use common::*;
use gtk4 as gtk;
use koema_onda::look::{self, Look};

/// What GTK kept of the sheet of `look`, as it writes it back: every rule it holds, with its
/// selector and declarations, but for the lines of the transitions.
fn kept(look: &Look) -> Vec<String> {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&look::css(look));
    provider
        .to_str()
        .lines()
        .filter(|line| !line.trim_start().starts_with("transition"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn without_animation_gtk_keeps_the_same_rules() {
    setup();
    let broadway = Broadway::start(78);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");

    let mut wrong = Vec::new();
    for dark in [true, false] {
        for high_contrast in [false, true] {
            for text_scale in [1.0, 1.25, 1.5] {
                let animated = Look {
                    high_contrast,
                    text_scale,
                    ..Look::new(dark)
                };
                let rules = kept(&animated);
                assert!(rules.iter().any(|line| line.ends_with('{')), "rules read");
                for (reduce_motion, motion_off) in [(true, false), (false, true), (true, true)] {
                    let still = kept(&Look {
                        reduce_motion,
                        motion_off,
                        ..animated
                    });
                    if still != rules {
                        let at = rules.iter().zip(&still).take_while(|(a, b)| a == b).count();
                        wrong.push(format!(
                            "dark {dark}, high contrast {high_contrast}, text {text_scale}, \
                             reduce {reduce_motion}, off {motion_off}: {} lines kept of {}, \
                             first difference at line {}: {:?} for {:?}",
                            still.len(),
                            rules.len(),
                            at + 1,
                            still.get(at),
                            rules.get(at),
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
