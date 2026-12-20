//! What sings now, in the Fila: three small copper bars in place of the number of the track that plays,
//! rising and falling while it plays and standing still in a pause. Copper is the one warm point of
//! KoemaOS's blue palette, the breast of the Biá that sings at dawn; in the Onda it marks only this.

use std::{cell::Cell, f64::consts::TAU, rc::Rc};

use gtk::prelude::*;
use gtk4 as gtk;

const BARS: usize = 3;
const WIDTH: f64 = 3.0;
const GAP: f64 = 2.5;
const HEIGHT: i32 = 14;
/// How long each bar takes to rise and fall, in seconds: different, so they never move as one.
const PERIODS: [f64; BARS] = [0.93, 0.71, 1.13];
/// Where each bar stands when the music does not play.
const STILL: [f64; BARS] = [0.45, 0.8, 0.6];

/// Whether the system asks for motion.
fn motion() -> bool {
    gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations())
}

/// How high each bar is, from 0 to 1, at `seconds`; `None` when the music does not play.
fn heights(seconds: Option<f64>) -> [f64; BARS] {
    let Some(seconds) = seconds else { return STILL };
    std::array::from_fn(|at| 0.3 + 0.7 * (seconds / PERIODS[at] * TAU / 2.0 + at as f64).sin().abs())
}

/// The bars of one row, which move while `playing` says so. They tick only while they are drawn and the
/// music plays: a drawing asked for (on the screen again, or the music going on) starts them again.
pub fn bars(playing: Rc<Cell<bool>>) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.add_css_class("cantando");
    area.set_content_width((BARS as f64 * WIDTH + (BARS - 1) as f64 * GAP).ceil() as i32);
    area.set_content_height(HEIGHT);
    area.set_halign(gtk::Align::Center);
    area.set_valign(gtk::Align::Center);
    area.set_can_target(false);
    let ticking = Rc::new(Cell::new(false));
    area.set_draw_func(move |area, cr, _, height| {
        let moves = playing.get() && motion();
        if moves && !ticking.replace(true) {
            let (playing, ticking) = (playing.clone(), ticking.clone());
            area.add_tick_callback(move |area, _| {
                if playing.get() && motion() && area.is_mapped() {
                    area.queue_draw();
                    return glib::ControlFlow::Continue;
                }
                ticking.set(false);
                // one more drawing, so that a pause shows the bars standing still
                area.queue_draw();
                glib::ControlFlow::Break
            });
        }
        let seconds = moves.then(|| glib::monotonic_time() as f64 / 1e6);
        let color = area.color();
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        let height = f64::from(height);
        for (at, high) in heights(seconds).into_iter().enumerate() {
            let tall = (height * high).max(WIDTH);
            let x = at as f64 * (WIDTH + GAP);
            // a bar with round ends, standing on the bottom
            let r = WIDTH / 2.0;
            cr.new_sub_path();
            cr.arc(x + r, height - tall + r, r, std::f64::consts::PI, 0.0);
            cr.arc(x + r, height - r, r, 0.0, std::f64::consts::PI);
            cr.close_path();
            let _ = cr.fill();
        }
    });
    area
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bars_move_apart_while_playing_and_stand_still_in_a_pause() {
        assert_eq!(heights(None), STILL);
        assert_eq!(heights(None), heights(None));
        for step in 0..200 {
            let now = heights(Some(f64::from(step) * 0.037));
            assert!(now.iter().all(|h| (0.3..=1.0).contains(h)), "{now:?}");
        }
        // they never rise and fall as one
        let apart = (0..200)
            .map(|step| heights(Some(f64::from(step) * 0.037)))
            .filter(|h| (h[0] - h[1]).abs() > 0.1 || (h[1] - h[2]).abs() > 0.1)
            .count();
        assert!(apart > 150, "{apart}");
    }
}
