//! The progress of the track drawn as a wave: the part already played ripples while the music plays and
//! lies flat when it stops; the part still to come is a straight, quiet line. It is drawn under the
//! position slider, which keeps the pointer, the keyboard and the screen reader: the slider's own line is
//! made transparent and its knob rides on the wave.

use std::{cell::Cell, f64::consts::TAU, rc::Rc};

use gtk::prelude::*;
use gtk4 as gtk;

/// The width of the slider's knob (its 14 px and the 2 px border on each side): its centre travels
/// from half of it to the width less half of it.
const KNOB: f64 = 18.0;
/// How high the wave goes from its middle, and how long one wave is.
const AMPLITUDE: f64 = 3.0;
const LENGTH: f64 = 28.0;
/// One wave goes by in this time while the music plays, in microseconds.
const PERIOD: f64 = 1_600_000.0;
/// The time the wave takes to rise or to lie down (the "slow" time of KoemaOS), in microseconds.
const SETTLE: f64 = 250_000.0;
const LINE: f64 = 4.0;
/// Where the wave flattens, at its start and at the knob.
const EASE: f64 = 12.0;

#[derive(Clone)]
pub struct Wave {
    pub area: gtk::DrawingArea,
    state: Rc<State>,
}

/// The wave's shape is worked out from the clock each time it is drawn, so that any drawing (a frame, or
/// a picture taken of the window) shows it as it is at that moment.
#[derive(Default)]
struct State {
    playing: Cell<bool>,
    /// When the music last started or stopped, and how high the wave was then (0 flat, 1 risen).
    changed: Cell<i64>,
    rise_then: Cell<f64>,
    /// The phase when the music last started or stopped.
    phase_then: Cell<f64>,
    ticking: Cell<Option<gtk::TickCallbackId>>,
}

/// Whether the system asks for motion: with it off the wave keeps its shape and never moves.
fn motion() -> bool {
    gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations())
}

impl State {
    fn target(&self) -> f64 {
        if self.playing.get() { 1.0 } else { 0.0 }
    }

    fn rise(&self, now: i64) -> f64 {
        let step = ((now - self.changed.get()) as f64 / SETTLE).clamp(0.0, 1.0);
        // eased to its end and never past it: no bounce
        let eased = 1.0 - (1.0 - step).powi(3);
        self.rise_then.get() + (self.target() - self.rise_then.get()) * eased
    }

    fn phase(&self, now: i64) -> f64 {
        if self.playing.get() && motion() {
            self.phase_then.get() + (now - self.changed.get()) as f64 / PERIOD * TAU
        } else {
            self.phase_then.get()
        }
    }
}

impl Wave {
    /// The wave of the place `adjustment` holds (under the bar's slider, or alone in the small window).
    pub fn new(adjustment: &gtk::Adjustment) -> Self {
        let area = gtk::DrawingArea::new();
        area.add_css_class("onda-linha");
        area.set_hexpand(true);
        // as high as the slider over it, so that the knob sits on the line
        area.set_content_height(16);
        area.set_can_target(false);
        area.set_can_focus(false);
        let state = Rc::new(State::default());
        {
            let adjustment = adjustment.clone();
            let state = state.clone();
            area.set_draw_func(move |area, cr, width, height| {
                draw(
                    area,
                    cr,
                    width,
                    height,
                    &adjustment,
                    &state,
                    glib::monotonic_time(),
                );
            });
        }
        let wave = Self { area, state };
        for signal in ["value-changed", "changed"] {
            let area = wave.area.clone();
            adjustment.connect_local(signal, false, move |_| {
                area.queue_draw();
                None
            });
        }
        let w = wave.clone();
        wave.area.connect_map(move |_| w.follow());
        let w = wave.clone();
        wave.area.connect_unmap(move |_| w.stop_ticking());
        wave
    }

    /// The music plays (the wave rises and moves) or not (it lies down).
    pub fn set_playing(&self, playing: bool) {
        let state = &self.state;
        if state.playing.get() == playing {
            return;
        }
        let now = glib::monotonic_time();
        let (rise, phase) = (state.rise(now), state.phase(now));
        state.playing.set(playing);
        state.changed.set(now);
        state.phase_then.set(phase % TAU);
        // off the screen, or with no motion, there is nothing to watch: it takes its last shape at once
        let settled = !self.area.is_mapped() || !motion();
        state.rise_then.set(if settled { state.target() } else { rise });
        self.area.queue_draw();
        self.follow();
    }

    /// Ticks while there is something to move: the wave going by, or rising or lying down.
    fn follow(&self) {
        let now = glib::monotonic_time();
        let settling = (self.state.rise(now) - self.state.target()).abs() > 1e-3;
        let moving = self.state.playing.get() && motion();
        if !self.area.is_mapped() || !(moving || settling) {
            self.stop_ticking();
            return;
        }
        if let Some(id) = self.state.ticking.take() {
            // already ticking
            self.state.ticking.set(Some(id));
            return;
        }
        let state = self.state.clone();
        let id = self.area.add_tick_callback(move |area, _| {
            area.queue_draw();
            let now = glib::monotonic_time();
            if !state.playing.get() && (state.rise(now) - state.target()).abs() < 1e-3 {
                state.ticking.set(None);
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        self.state.ticking.set(Some(id));
    }

    fn stop_ticking(&self) {
        if let Some(id) = self.state.ticking.take() {
            id.remove();
        }
    }
}

fn draw(
    area: &gtk::DrawingArea,
    cr: &gtk::cairo::Context,
    width: i32,
    height: i32,
    adjustment: &gtk::Adjustment,
    state: &State,
    now: i64,
) {
    let (width, height) = (f64::from(width), f64::from(height));
    let span = adjustment.upper() - adjustment.lower();
    let fraction = if span > 0.0 {
        ((adjustment.value() - adjustment.lower()) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (start, end) = (KNOB / 2.0, (width - KNOB / 2.0).max(KNOB / 2.0));
    let at = start + (end - start) * fraction;
    let middle = height / 2.0;
    let color = area.color();
    let (r, g, b) = (
        f64::from(color.red()),
        f64::from(color.green()),
        f64::from(color.blue()),
    );
    cr.set_line_width(LINE);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    // what is still to come: straight and quiet
    if at < end {
        cr.set_source_rgba(r, g, b, 0.22);
        cr.move_to(at, middle);
        cr.line_to(end, middle);
        let _ = cr.stroke();
    }
    // what was played: the wave, flat where it meets the start and the knob
    if at > start {
        let high = AMPLITUDE * state.rise(now);
        let phase = state.phase(now);
        cr.set_source_rgb(r, g, b);
        let mut x = start;
        cr.move_to(x, middle);
        while x < at {
            x = (x + 1.0).min(at);
            let fade = ((x - start) / EASE).min((at - x) / EASE).clamp(0.0, 1.0);
            let fade = fade * fade * (3.0 - 2.0 * fade);
            cr.line_to(x, middle + high * fade * (x / LENGTH * TAU - phase).sin());
        }
        let _ = cr.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wave_rises_and_lies_down_in_the_slow_time_and_never_goes_past_its_end() {
        let state = State::default();
        state.playing.set(true);
        let heights: Vec<f64> = (0..=10)
            .map(|step| state.rise(step * SETTLE as i64 / 10))
            .collect();
        assert_eq!(heights[0], 0.0);
        assert!(
            (heights[10] - 1.0).abs() < 1e-9,
            "risen at the end of the slow time"
        );
        assert!(
            heights
                .windows(2)
                .all(|pair| pair[1] >= pair[0] && pair[1] <= 1.0),
            "no bounce: {heights:?}"
        );
        assert_eq!(state.rise(SETTLE as i64 * 3), 1.0);
        state.playing.set(false);
        state.rise_then.set(1.0);
        state.changed.set(1_000_000);
        assert_eq!(state.rise(1_000_000 + SETTLE as i64), 0.0);
    }
}
