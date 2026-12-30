//! Two fingers up or down over a slider that lies: GTK moves it only with what goes sideways, and with the clicks of
//! a wheel. Here what goes up or down is gathered into steps, each of them worth a click of the wheel.

use std::cell::Cell;

use gtk::{gdk, glib, prelude::*};
use gtk4 as gtk;

/// How far the fingers go for one step: what GTK itself takes for a click of the wheel.
const STEP: f64 = 10.0;
/// How far a gesture goes before it is known whether it is sideways: fingers never go quite straight.
const KNOWN: f64 = 4.0;
/// A pause this long, in milliseconds, ends the gesture, also when nothing says that the fingers were lifted.
const SILENCE: u32 = 400;

/// Where the gesture goes, known once and until it ends: one gesture never moves the slider in both ways.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Unknown,
    Upright,
    Sideways,
}

/// One gesture: what it went and was not yet a step.
#[derive(Clone, Copy)]
pub struct Gathered {
    way: Way,
    aside: f64,
    left: f64,
    last: u32,
}

impl Default for Gathered {
    fn default() -> Self {
        Self {
            way: Way::Unknown,
            aside: 0.0,
            left: 0.0,
            last: 0,
        }
    }
}

impl Gathered {
    /// The fingers went this far, sideways and down, at `time` (milliseconds of the display's clock). The steps down
    /// that it makes, less than none for up; `None` when the gesture is sideways, and so GTK's.
    pub fn went(&mut self, (aside, down): (f64, f64), time: u32) -> Option<i32> {
        if time.wrapping_sub(self.last) >= SILENCE {
            *self = Self::default();
        }
        self.last = time;
        self.aside += aside;
        self.left += down;
        if self.way == Way::Unknown && self.aside.abs().max(self.left.abs()) >= KNOWN {
            self.way = if self.aside.abs() > self.left.abs() {
                Way::Sideways
            } else {
                Way::Upright
            };
        }
        if self.way == Way::Sideways {
            return None;
        }
        let steps = (self.left / STEP).trunc();
        self.left -= steps * STEP;
        Some(steps as i32)
    }
}

/// Has `slider` moved by two fingers that go up (more) or down (less), by its own step.
pub fn follow(slider: &gtk::Scale) {
    let events = gtk::EventControllerLegacy::new();
    // before the slider's own, which counts what goes sideways
    events.set_propagation_phase(gtk::PropagationPhase::Capture);
    let gathered = Cell::new(Gathered::default());
    let weak = slider.downgrade();
    events.connect_event(move |_, event| {
        let Some((slider, event)) = weak.upgrade().zip(event.downcast_ref::<gdk::ScrollEvent>()) else {
            return glib::Propagation::Proceed;
        };
        if event.is_stop() {
            // what was left of a step goes with the gesture; GTK is told too, for its own count
            gathered.take();
            return glib::Propagation::Proceed;
        }
        // the clicks of the wheel stay GTK's
        if event.unit() != gdk::ScrollUnit::Surface {
            return glib::Propagation::Proceed;
        }
        // up is more, however the system has the page follow the fingers: so does the wheel over a slider
        let way = match event.relative_direction() {
            gdk::ScrollRelativeDirection::Inverted => -1.0,
            _ => 1.0,
        };
        let (aside, down) = event.deltas();
        let mut now = gathered.get();
        let steps = now.went((aside, down * way), event.time());
        gathered.set(now);
        match steps {
            None => glib::Propagation::Proceed,
            Some(steps) => {
                if steps != 0 {
                    slider
                        .set_value(slider.value() - f64::from(steps) * slider.adjustment().step_increment());
                }
                glib::Propagation::Stop
            }
        }
    });
    slider.add_controller(events);
}
