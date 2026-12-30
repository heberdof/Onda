//! A window that opens or closes changes what is under the pointer: the second press of a double click would answer
//! a question nobody read, or choose what was beneath. The windows of the program do not take that press. After one
//! closes, a pointer that moves away from where it rested is a person who chose another place: its presses are taken.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gtk::{gdk, glib, prelude::*};
use gtk4 as gtk;

/// What the windows know of the last one of them that opened or closed.
#[derive(Default)]
pub struct SecondClick {
    /// The time, by the display's clock, of the last thing the person did in any of them; 0 when nothing yet.
    last: Cell<u32>,
    /// When one opened or closed, by our clock, and what `last` was then.
    changed: Cell<Option<(Instant, u32)>>,
    /// Whether what changed is only that one closed: moving the pointer away then ends the wait.
    closed: Cell<bool>,
    /// Where the pointer rests since then, and whether it has moved away from there.
    rests: RefCell<Option<Rest>>,
    moved: Cell<bool>,
}

/// A place in a window. It is not compared with one in another window: the display tells where the pointer is only inside
/// each.
struct Rest {
    window: glib::WeakRef<gtk::Widget>,
    at: (f64, f64),
}

impl SecondClick {
    /// `window` may open or close over another of the program, or be the one beneath.
    pub fn watch(self: &Rc<Self>, window: &impl IsA<gtk::Widget>) {
        let events = gtk::EventControllerLegacy::new();
        events.set_name(Some("second-click"));
        events.set_propagation_phase(gtk::PropagationPhase::Capture);
        let this = self.clone();
        events.connect_event(move |events, event| {
            let pressed = matches!(
                event.event_type(),
                gdk::EventType::ButtonPress | gdk::EventType::TouchBegin
            );
            let window = events.widget().expect("the controller is on a widget");
            let settings = window.settings();
            let time = settings.gtk_double_click_time().max(0) as u32;
            // a finger has no place where it rests: only the pause tells
            let moved = this.moved.get() && event.event_type() == gdk::EventType::ButtonPress;
            if pressed && !moved && this.is_second(event.time(), time) {
                this.refused(event.time());
                return glib::Propagation::Stop;
            }
            if event.time() != 0 {
                this.last.set(event.time());
            }
            glib::Propagation::Proceed
        });
        window.add_controller(events);
        // where the pointer enters the window is told apart from its movements, which GTK joins
        let pointer = gtk::EventControllerMotion::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        let this = self.clone();
        pointer.connect_enter(move |pointer, x, y| this.follow(pointer, (x, y)));
        let this = self.clone();
        pointer.connect_motion(move |pointer, x, y| this.follow(pointer, (x, y)));
        window.add_controller(pointer);
    }

    /// One of the windows opens now, or what is under the pointer changes in one that stays.
    pub fn changes(&self) {
        self.begin(false);
    }

    /// One of the windows closes now. While one that opened still waits for the pause, that goes on.
    pub fn closes(&self) {
        let time =
            gtk::Settings::default().map_or(400, |system| system.gtk_double_click_time().max(0) as u32);
        let recent = |(changed, _): (Instant, u32)| changed.elapsed() <= Duration::from_millis(time.into());
        self.begin(self.closed.get() || !self.changed.get().is_some_and(recent));
    }

    fn begin(&self, closed: bool) {
        self.closed.set(closed);
        self.moved.set(false);
        self.rests.take();
        self.again();
    }

    /// The wait begins again.
    fn again(&self) {
        self.changed.set(Some((Instant::now(), self.last.get())));
    }

    /// The pointer is somewhere in a window: the first place after one closed is where it rests.
    fn follow(&self, pointer: &gtk::EventControllerMotion, at: (f64, f64)) {
        let Some(window) = pointer
            .widget()
            .filter(|_| self.closed.get() && !self.moved.get())
        else {
            return;
        };
        // as far as the system has a hand go before it is dragging something: less is a tremble
        let tolerance = f64::from(window.settings().gtk_dnd_drag_threshold());
        let mut rests = self.rests.borrow_mut();
        match &*rests {
            Some(rest) if rest.window.upgrade().as_ref() == Some(&window) => {
                let away = (at.0 - rest.at.0).hypot(at.1 - rest.at.1);
                self.moved.set(away > tolerance);
            }
            _ => {
                *rests = Some(Rest {
                    window: window.downgrade(),
                    at,
                })
            }
        }
    }

    /// Only for the tests: whether moving the pointer away ends the wait.
    #[cfg(feature = "test-hooks")]
    pub fn ends_by_moving(&self) -> bool {
        self.closed.get()
    }

    /// Only for the tests: whether the pointer has moved away since one closed; `None` while no window has seen it.
    #[cfg(feature = "test-hooks")]
    pub fn has_moved(&self) -> Option<bool> {
        self.rests.borrow().is_some().then(|| self.moved.get())
    }

    /// A press at `at` was not taken. The next one that comes with it is not either: the third of a triple click.
    pub fn refused(&self, at: u32) {
        if at != 0 {
            self.last.set(at);
        }
        self.again();
    }

    /// Whether a press at `at` (the display's clock) is within `time` milliseconds of the change: by the display's
    /// clock, as a program that was busy sees the press late; or by ours, as a window closed by the desktop's
    /// own button saw no press.
    pub fn is_second(&self, at: u32, time: u32) -> bool {
        self.changed.get().is_some_and(|(changed, last)| {
            (last != 0 && at.wrapping_sub(last) <= time)
                || changed.elapsed() <= Duration::from_millis(time.into())
        })
    }
}
