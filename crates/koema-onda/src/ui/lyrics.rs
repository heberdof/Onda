//! The words of the song that plays, in "Reproduzindo agora": a list that scrolls, with the line being sung in
//! evidence. That line is only drawn otherwise: nothing a screen reader follows changes when it passes.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use gtk::prelude::*;
use gtk4 as gtk;

use crate::{
    lyrics::{self, Line},
    player::{Player, State},
    track::Track,
};

/// How long the list takes to bring a line to its middle (the time of the style sheet), in microseconds.
const SLIDE: f64 = 333_000.0;
/// The list does not take the person back so soon after a scroll of their own, in microseconds.
const BY_HAND: i64 = 4_000_000;
/// The place is asked again at least this often while the music plays: a start may take its time.
const LONGEST: Duration = Duration::from_secs(1);
/// And not more often than this, when the sound stops just before a line.
const SHORTEST: Duration = Duration::from_millis(50);
/// The most lines made in one turn of the window.
const PIECE: usize = 50;

#[derive(Clone)]
pub struct Lyrics {
    pub root: gtk::ScrolledWindow,
    state: Rc<Shown>,
}

struct Shown {
    player: Player,
    list: gtk::ListBox,
    /// The text the lines are of.
    text: RefCell<Option<std::sync::Arc<str>>>,
    lines: RefCell<Vec<Line>>,
    /// How many lines have their rows: a page that is not seen makes none.
    made: Cell<usize>,
    sung: Cell<Option<(usize, usize)>>,
    waking: Cell<Option<glib::SourceId>>,
    sliding: Cell<Option<gtk::TickCallbackId>>,
    /// The list scrolls by itself now.
    ours: Cell<bool>,
    scrolled_by_hand: Cell<Option<i64>>,
}

impl Lyrics {
    pub fn new(player: &Player) -> Self {
        let list = gtk::ListBox::new();
        list.add_css_class("letra");
        list.set_selection_mode(gtk::SelectionMode::None);
        let root = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .vexpand(true)
            .min_content_height(96)
            .visible(false)
            .child(&list)
            .build();
        let state = Rc::new(Shown {
            player: player.clone(),
            list,
            text: RefCell::default(),
            lines: RefCell::default(),
            made: Cell::default(),
            sung: Cell::default(),
            waking: Cell::default(),
            sliding: Cell::default(),
            ours: Cell::default(),
            scrolled_by_hand: Cell::default(),
        });
        let words = Self { root, state };
        let shown = Rc::downgrade(&words.state);
        words.root.vadjustment().connect_value_changed(move |_| {
            if let Some(shown) = shown.upgrade().filter(|shown| !shown.ours.get()) {
                shown.scrolled_by_hand.set(Some(glib::monotonic_time()));
            }
        });
        let this = words.downgrade();
        words.root.connect_map(move |_| {
            if let Some(words) = this() {
                words.follow(false);
            }
        });
        words
    }

    fn downgrade(&self) -> impl Fn() -> Option<Self> + 'static {
        let (root, state) = (self.root.downgrade(), Rc::downgrade(&self.state));
        move || {
            Some(Self {
                root: root.upgrade()?,
                state: state.upgrade()?,
            })
        }
    }

    /// Shows the words of `track`. Tells if it has any.
    pub fn show_track(&self, track: Option<&Track>) -> bool {
        let shown = &self.state;
        let text = track.and_then(|track| track.lyrics.clone());
        let title = track.map_or("", |track| track.title.as_str());
        shown
            .list
            .update_property(&[gtk::accessible::Property::Label(title)]);
        if *shown.text.borrow() != text {
            self.rest();
            let lines = text.as_deref().map(lyrics::lines).unwrap_or_default();
            shown.list.remove_all();
            shown.made.set(0);
            self.root.set_visible(!lines.is_empty());
            shown.text.replace(text);
            shown.lines.replace(lines);
            shown.sung.set(None);
            shown.scrolled_by_hand.set(None);
            self.scroll_to(0.0);
        }
        self.follow(false);
        self.root.get_visible()
    }

    /// Under the cover the words begin at the top; beside it, a few are in the middle.
    pub fn show_under(&self, under: bool) {
        let place = if under {
            gtk::Align::Start
        } else {
            gtk::Align::Center
        };
        self.state.list.set_valign(place);
    }

    /// Looks at where the song is, puts that line in evidence, and wakes again when the next one begins. Called when
    /// anything but the passing of time moves the place; `slide` when the person sees the line change.
    pub fn follow(&self, slide: bool) {
        let shown = &self.state;
        if let Some(waking) = shown.waking.take() {
            waking.remove();
        }
        let lines = shown.lines.borrow();
        if !self.root.is_mapped() {
            return;
        }
        if shown.made.get() < lines.len() {
            // some at each turn of the window, which goes on drawing between them
            let mut letters = 0;
            for line in &lines[shown.made.get()..] {
                shown.list.append(&row(line));
                shown.made.set(shown.made.get() + 1);
                letters += line.text.len() + lyrics::MAX_LETTERS / PIECE;
                if letters >= lyrics::MAX_LETTERS {
                    break;
                }
            }
            let this = self.downgrade();
            let more = glib::idle_add_local_once(move || {
                if let Some(words) = this() {
                    words.state.waking.set(None);
                    words.follow(false);
                }
            });
            shown.waking.set(Some(more));
            return;
        }
        if lines.first().is_none_or(|line| line.at.is_none()) {
            return;
        }
        let place = shown.player.position().map(|place| place as i64);
        let sung = place.and_then(|at| lyrics::sung(&lines, at));
        self.put_in_evidence(sung, slide);
        if shown.player.state() != State::Playing {
            return;
        }
        let place = place.unwrap_or(0);
        let next = lines.iter().filter_map(|line| line.at).find(|at| *at > place);
        let this = self.downgrade();
        let waking = glib::timeout_add_local_once(until(next, place), move || {
            if let Some(words) = this() {
                words.state.waking.set(None);
                words.follow(true);
            }
        });
        shown.waking.set(Some(waking));
    }

    fn put_in_evidence(&self, sung: Option<(usize, usize)>, slide: bool) {
        let shown = &self.state;
        let was = shown.sung.replace(sung);
        if was == sung {
            return;
        }
        let rows = |of: Option<(usize, usize)>| -> Vec<_> {
            let (first, last) = of.unwrap_or((1, 0));
            (first..=last)
                .filter_map(|at| shown.list.row_at_index(at as i32))
                .collect()
        };
        for row in rows(was) {
            row.remove_css_class("letra-atual");
        }
        let now = rows(sung);
        for row in &now {
            row.add_css_class("letra-atual");
        }
        if let [first, ..] = &now[..] {
            self.bring(first, &now[now.len() - 1], slide);
        }
    }

    /// Brings the lines from `first` to `last` to the middle, unless the person is reading elsewhere in the words.
    fn bring(&self, first: &gtk::ListBoxRow, last: &gtk::ListBoxRow, slide: bool) {
        let shown = &self.state;
        self.stop_sliding();
        let by_hand = shown.scrolled_by_hand.get();
        let reading = by_hand.is_some_and(|then| glib::monotonic_time() - then < BY_HAND);
        if reading || shown.list.focus_child().is_some() {
            return;
        }
        let (this, first, last) = (self.downgrade(), first.downgrade(), last.downgrade());
        let from = self.root.vadjustment().value();
        let begun = Cell::new(None);
        let id = self.root.add_tick_callback(move |root, clock| {
            let (Some(words), Some(first), Some(last)) = (this(), first.upgrade(), last.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            let bounds = |row: &gtk::ListBoxRow| {
                let place = row.compute_bounds(&words.state.list)?;
                (place.height() > 0.0).then_some(place)
            };
            let Some(place) = bounds(&first).zip(bounds(&last)).map(|(a, b)| a.union(&b)) else {
                return glib::ControlFlow::Continue;
            };
            let Some(begun) = begun.get() else {
                // the line has its new size only after this frame
                begun.set(Some(clock.frame_time()));
                return glib::ControlFlow::Continue;
            };
            let adjustment = root.vadjustment();
            // of lines that do not fit, the first is the one to read
            let above = (adjustment.page_size() - f64::from(place.height())).max(0.0) / 2.0;
            let to = f64::from(place.y()) - above;
            let to = to.clamp(0.0, (adjustment.upper() - adjustment.page_size()).max(0.0));
            let moves =
                slide && gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations());
            let step = if moves {
                slid(clock.frame_time() - begun)
            } else {
                1.0
            };
            words.scroll_to(from + (to - from) * step);
            if step < 1.0 {
                return glib::ControlFlow::Continue;
            }
            words.state.sliding.set(None);
            glib::ControlFlow::Break
        });
        shown.sliding.set(Some(id));
    }

    fn scroll_to(&self, place: f64) {
        self.state.ours.set(true);
        self.root.vadjustment().set_value(place);
        self.state.ours.set(false);
    }

    fn stop_sliding(&self) {
        if let Some(sliding) = self.state.sliding.take() {
            sliding.remove();
        }
    }

    /// Nothing wakes until it is looked at again.
    fn rest(&self) {
        self.stop_sliding();
        if let Some(waking) = self.state.waking.take() {
            waking.remove();
        }
    }

    /// Whether something will wake by itself.
    #[cfg(feature = "test-hooks")]
    pub fn is_waiting(&self) -> bool {
        let waking = self.state.waking.take();
        let waits = waking.is_some();
        self.state.waking.set(waking);
        waits
    }
}

/// How long to wait at `place` for the line that begins at `next`.
fn until(next: Option<i64>, place: i64) -> Duration {
    let wait = next.map_or(LONGEST, |at| Duration::from_nanos(at.abs_diff(place)));
    // a whole millisecond past it, or the clock may wake just before
    (wait + Duration::from_millis(1)).clamp(SHORTEST, LONGEST)
}

/// How much of its way the list went, so long after it began: eased to its end, and never past it.
fn slid(passed: i64) -> f64 {
    1.0 - (1.0 - (passed as f64 / SLIDE).clamp(0.0, 1.0)).powi(3)
}

fn row(line: &Line) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.add_css_class(if line.at.is_some() {
        "letra-linha"
    } else {
        "letra-parada"
    });
    row.set_activatable(false);
    // the pointer scrolls and passes: only the keyboard reads line by line
    row.set_focus_on_click(false);
    if line.text.is_empty() {
        row.add_css_class("letra-pausa");
        row.set_focusable(false);
        row.set_accessible_role(gtk::AccessibleRole::Presentation);
        return row;
    }
    let inside = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let mark = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    mark.add_css_class("letra-marca");
    let words = gtk::Label::builder()
        .label(&line.text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .hexpand(true)
        .build();
    inside.append(&mark);
    inside.append(&words);
    row.set_child(Some(&inside));
    row.update_property(&[gtk::accessible::Property::Label(&line.text)]);
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_that_does_not_move_does_not_wake_the_page_all_the_time() {
        let ms = Duration::from_millis;
        assert_eq!(
            until(Some(2_000_300_000), 2_000_000_000),
            ms(50),
            "just before a line"
        );
        assert_eq!(until(Some(2_300_000_000), 2_000_000_000), ms(301));
        assert_eq!(until(Some(9_000_000_000), 2_000_000_000), ms(1000));
        assert_eq!(until(None, 0), ms(1000));
    }

    #[test]
    fn the_list_slides_to_its_place_in_a_third_of_a_second_with_no_way_back() {
        let way: Vec<f64> = (0..=40).map(|frame| slid(frame * 10_000)).collect();
        assert!(way.is_sorted() && way[0] == 0.0 && way[1] < 0.1 && way[33] < 1.0);
        assert_eq!(way[34..], [1.0; 7]);
    }
}
