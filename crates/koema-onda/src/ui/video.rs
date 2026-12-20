//! The video page: the frame, clean, on black, and over it the controls (the way back, and the bar of the
//! window: the track, the progress, the transport, the mode, the volume, full screen and the small window). The controls show when the pointer moves or a key is
//! pressed and go by themselves after a few seconds of rest, taking the pointer with them; while the
//! pointer rests on them, or while the video is paused, they stay.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gstreamer as gst;
use gstreamer::prelude::*;
use gtk::prelude::*;
use gtk4 as gtk;

use super::bar::{Bar, Kind};
use crate::{
    i18n::gettext,
    player::{Player, State},
    track::Track,
};

/// How long the controls stay after the last sign of the person.
pub const REST: Duration = Duration::from_secs(3);

/// How far an arrow key moves the position, and the volume.
pub const SEEK_STEP: u64 = 5_000_000_000;
pub const VOLUME_STEP: f64 = 0.05;

/// When the controls show and when they go. It knows nothing of the clock: it is told the time, so
/// that a test drives it without waiting.
#[derive(Debug, Clone)]
pub struct Rule {
    shown: bool,
    last: Instant,
    held: bool,
    paused: bool,
}

impl Rule {
    pub fn new(now: Instant) -> Self {
        Self {
            shown: true,
            last: now,
            held: false,
            paused: false,
        }
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// The pointer moved or a key was pressed. Says whether what is shown changed.
    pub fn activity(&mut self, now: Instant) -> bool {
        self.last = now;
        !std::mem::replace(&mut self.shown, true)
    }

    /// The pointer came onto the controls (or left them).
    pub fn held(&mut self, held: bool, now: Instant) -> bool {
        self.held = held;
        self.last = now;
        !std::mem::replace(&mut self.shown, true) && held
    }

    /// The video was paused (or goes on): paused, the controls stay.
    pub fn paused(&mut self, paused: bool, now: Instant) -> bool {
        self.paused = paused;
        self.last = now;
        paused && !std::mem::replace(&mut self.shown, true)
    }

    /// Time went by. Says whether what is shown changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        let rested = now.saturating_duration_since(self.last) >= REST;
        if self.shown && rested && !self.held && !self.paused {
            self.shown = false;
            return true;
        }
        false
    }
}

/// What a key does on the video page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    PlayPause,
    Back,
    Forward,
    VolumeUp,
    VolumeDown,
    Fullscreen,
    /// Esc: leaves full screen, and does nothing otherwise.
    Leave,
}

/// The keys of the page: space plays and pauses, the left and right arrows move five seconds, up and
/// down the volume, `F` and `F11` toggle full screen, Esc leaves it.
pub fn key_action(key: gtk::gdk::Key) -> Option<Action> {
    use gtk::gdk::Key;
    match key {
        Key::space => Some(Action::PlayPause),
        Key::Left => Some(Action::Back),
        Key::Right => Some(Action::Forward),
        Key::Up => Some(Action::VolumeUp),
        Key::Down => Some(Action::VolumeDown),
        Key::f | Key::F | Key::F11 => Some(Action::Fullscreen),
        Key::Escape => Some(Action::Leave),
        _ => None,
    }
}

/// Makes the sink that hands the video to GTK 4, and the widget that shows it. When GTK draws with
/// GL the sink goes inside `glsinkbin`, as the sink's own documentation says; otherwise plainly, after
/// a converter.
pub fn make_sink() -> Result<(gst::Element, gtk::Widget, gtk::gdk::Paintable), String> {
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        let _ = gstgtk4::plugin_register_static();
    });
    let make = |name: &str| {
        gst::ElementFactory::make(name)
            .build()
            .map_err(|error| format!("koema-onda: {name} cannot be made: {error}"))
    };
    let sink = make("gtk4paintablesink")?;
    let widget: gtk::Widget = gstgtk4::RenderWidget::new(&sink).upcast();
    let paintable = sink.property::<gtk::gdk::Paintable>("paintable");
    let with_gl = paintable
        .property::<Option<gtk::gdk::GLContext>>("gl-context")
        .is_some();
    let element = if with_gl {
        gst::ElementFactory::make("glsinkbin")
            .property("sink", &sink)
            .build()
            .map_err(|error| error.to_string())?
    } else {
        let bin = gst::Bin::new();
        let convert = make("videoconvert")?;
        bin.add_many([&convert, &sink])
            .map_err(|error| error.to_string())?;
        convert.link(&sink).map_err(|error| error.to_string())?;
        let pad = convert.static_pad("sink").ok_or("the converter has no input")?;
        let ghost = gst::GhostPad::with_target(&pad).map_err(|error| error.to_string())?;
        bin.add_pad(&ghost).map_err(|error| error.to_string())?;
        bin.upcast()
    };
    Ok((element, widget, paintable))
}

fn icon_button(icon: &str, name: &str, classes: &[&str]) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    for class in classes {
        button.add_css_class(class);
    }
    button.set_tooltip_text(Some(name));
    button.update_property(&[gtk::accessible::Property::Label(name)]);
    button
}

#[derive(Clone)]
pub struct VideoPage {
    pub root: gtk::Overlay,
    pub back: gtk::Button,
    /// The bar over the picture: the same as the window's.
    pub bar: Bar,
    pub play: gtk::Button,
    pub previous: gtk::Button,
    pub next: gtk::Button,
    pub fullscreen: gtk::Button,
    pub position: gtk::Scale,
    pub volume: gtk::Scale,
    top: gtk::Revealer,
    bottom: gtk::Revealer,
    frame: gtk::Widget,
    /// What the sink paints into, when the picture is GTK's.
    paintable: Option<gtk::gdk::Paintable>,
    rule: Rc<RefCell<Rule>>,
    last_pointer: Rc<Cell<(f64, f64)>>,
    double_click: Rc<RefCell<Vec<Box<dyn Fn()>>>>,
    player: Player,
}

impl VideoPage {
    /// The page, and the sink of the player's picture: it is the GTK 4 one from here on.
    pub fn new(player: &Player) -> Result<Self, String> {
        let (sink, frame, paintable) = make_sink()?;
        player.set_video_sink(&sink);
        let mut page = Self::with_frame(player, frame);
        page.bar.set_video_frames(Some(&paintable));
        page.paintable = Some(paintable);
        Ok(page)
    }

    /// The page around any widget that shows the picture (a test hands one that is not GTK's).
    pub fn with_frame(player: &Player, frame: gtk::Widget) -> Self {
        let root = gtk::Overlay::new();
        root.add_css_class("video-page");
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_focusable(true);
        frame.set_hexpand(true);
        frame.set_vexpand(true);
        root.set_child(Some(&frame));

        // on top: the way back
        let back = icon_button("go-previous-symbolic", &gettext("Voltar"), &["flat", "video-ctl"]);
        let top_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        top_row.add_css_class("video-top");
        top_row.append(&back);
        let top = gtk::Revealer::new();
        top.set_child(Some(&top_row));
        top.set_reveal_child(true);
        top.set_valign(gtk::Align::Start);
        top.set_halign(gtk::Align::Fill);
        top.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        top.set_transition_duration(167);

        // at the bottom: the bar of the window, over the picture
        let bar = Bar::new(player, Kind::Video);
        let bottom_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
        bottom_box.add_css_class("video-bottom");
        bottom_box.append(&bar.root);
        let bottom = gtk::Revealer::new();
        bottom.set_child(Some(&bottom_box));
        bottom.set_reveal_child(true);
        bottom.set_valign(gtk::Align::End);
        bottom.set_halign(gtk::Align::Fill);
        bottom.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        bottom.set_transition_duration(167);

        root.add_overlay(&top);
        root.add_overlay(&bottom);

        let page = Self {
            root,
            back,
            play: bar.play.clone(),
            previous: bar.previous.clone(),
            next: bar.next.clone(),
            fullscreen: bar.fullscreen.clone(),
            position: bar.position.clone(),
            volume: bar.volume.clone(),
            bar,
            top,
            bottom,
            frame,
            paintable: None,
            rule: Rc::new(RefCell::new(Rule::new(Instant::now()))),
            last_pointer: Rc::default(),
            double_click: Rc::default(),
            player: player.clone(),
        };
        page.wire();
        page
    }

    fn wire(&self) {
        // the pointer: moving over the page shows the controls; resting on them keeps them
        let motion = gtk::EventControllerMotion::new();
        let this = self.clone();
        motion.connect_motion(move |_, x, y| {
            // a pointer that did not move (the cursor going away makes the toolkit say it again) is not a sign
            if this.last_pointer.replace((x, y)) != (x, y) {
                this.activity_at(Instant::now());
            }
        });
        self.root.add_controller(motion);
        for revealer in [&self.top, &self.bottom] {
            let held = gtk::EventControllerMotion::new();
            let this = self.clone();
            held.connect_enter(move |_, _, _| this.hold_at(true, Instant::now()));
            let this = self.clone();
            held.connect_leave(move |_| this.hold_at(false, Instant::now()));
            revealer.add_controller(held);
        }
        // a click anywhere is a sign too, and two make full screen
        let click = gtk::GestureClick::new();
        let this = self.clone();
        click.connect_pressed(move |_, presses, _, _| {
            this.activity_at(Instant::now());
            if presses == 2 {
                this.double_clicked();
            }
        });
        self.frame.add_controller(click);

        // time passing: the rule is asked four times a second
        let weak = self.root.downgrade();
        let this = self.clone();
        glib::timeout_add_local(Duration::from_millis(250), move || {
            let Some(root) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if root.is_mapped() {
                this.tick_at(Instant::now());
                this.show_position(
                    this.player.position(),
                    this.player
                        .duration()
                        .or(this.player.current_track().and_then(|track| track.duration)),
                );
            }
            glib::ControlFlow::Continue
        });
    }

    /// The frame was double clicked.
    pub fn double_clicked(&self) {
        for hook in self.double_click.borrow().iter() {
            hook();
        }
    }

    /// Calls `hook` when the frame is double clicked.
    pub fn connect_double_click(&self, hook: impl Fn() + 'static) {
        self.double_click.borrow_mut().push(Box::new(hook));
    }

    fn apply(&self) {
        let shown = self.rule.borrow().shown();
        self.top.set_reveal_child(shown);
        self.bottom.set_reveal_child(shown);
        // the pointer goes with the controls
        self.root
            .set_cursor_from_name(if shown { None } else { Some("none") });
    }

    /// The pointer moved or a key was pressed, `now`.
    pub fn activity_at(&self, now: Instant) {
        let changed = self.rule.borrow_mut().activity(now);
        if changed {
            self.apply();
        }
    }

    /// The pointer came onto the controls, or left them.
    pub fn hold_at(&self, held: bool, now: Instant) {
        if self.rule.borrow_mut().held(held, now) {
            self.apply();
        }
    }

    /// Time went by: it is `now`.
    pub fn tick_at(&self, now: Instant) {
        if self.rule.borrow_mut().tick(now) {
            self.apply();
        }
    }

    /// The page was just put on the screen: the controls are there for a moment.
    pub fn entered(&self) {
        let now = Instant::now();
        let mut rule = self.rule.borrow_mut();
        *rule = Rule::new(now);
        rule.paused(self.player.state() != State::Playing, now);
        drop(rule);
        self.apply();
        self.root.grab_focus();
    }

    /// What the picture is painted into, for another place that shows a frame of the video.
    pub fn paintable(&self) -> Option<gtk::gdk::Paintable> {
        self.paintable.clone()
    }

    /// The size of the frames that reached the window's sink, once one has (none before).
    pub fn picture_size(&self) -> Option<(i32, i32)> {
        let paintable = self.paintable.as_ref()?;
        let size = (paintable.intrinsic_width(), paintable.intrinsic_height());
        (size.0 > 0 && size.1 > 0).then_some(size)
    }

    pub fn controls_shown(&self) -> bool {
        self.rule.borrow().shown()
    }

    /// Whether the pointer is hidden over the page (the cursor of the widget is "none").
    pub fn pointer_hidden(&self) -> bool {
        self.root
            .cursor()
            .is_some_and(|cursor| cursor.name().as_deref() == Some("none"))
    }

    pub fn show_state(&self, state: State) {
        self.bar.show_state(state);
        let changed = self
            .rule
            .borrow_mut()
            .paused(state != State::Playing, Instant::now());
        if changed {
            self.apply();
        }
    }

    pub fn show_track(&self, track: Option<&Track>, can_next: bool, can_previous: bool) {
        self.bar.show_track(track, can_next, can_previous);
    }

    pub fn show_volume(&self, volume: f64) {
        if (self.volume.value() - volume).abs() > 1e-9 {
            self.volume.set_value(volume);
        }
    }

    pub fn show_fullscreen(&self, on: bool) {
        self.bar.show_fullscreen(on);
    }

    pub fn show_position(&self, position: Option<u64>, duration: Option<u64>) {
        self.bar.show_position(position, duration);
    }

    /// What a key of the page asks for. The Ui does what needs the window (full screen).
    pub fn do_action(&self, action: Action) {
        match action {
            Action::PlayPause => self.player.toggle(),
            Action::Back | Action::Forward => {
                let now = self.player.position().unwrap_or(0);
                let to = match action {
                    Action::Back => now.saturating_sub(SEEK_STEP),
                    _ => now + SEEK_STEP,
                };
                let to = self.player.duration().map_or(to, |end| to.min(end));
                self.player.seek(to);
            }
            Action::VolumeUp => self.player.set_volume(self.player.volume() + VOLUME_STEP),
            Action::VolumeDown => self.player.set_volume(self.player.volume() - VOLUME_STEP),
            Action::Fullscreen | Action::Leave => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controls_go_after_the_rest_and_come_back_with_a_sign() {
        let t0 = Instant::now();
        let mut rule = Rule::new(t0);
        assert!(rule.shown());
        assert!(!rule.tick(t0 + Duration::from_millis(2900)), "not yet");
        assert!(rule.tick(t0 + REST), "gone after three seconds of rest");
        assert!(!rule.shown());
        assert!(rule.activity(t0 + Duration::from_secs(10)), "a sign shows them");
        assert!(
            !rule.tick(t0 + Duration::from_secs(12)),
            "the three seconds start again"
        );
        assert!(rule.tick(t0 + Duration::from_secs(13)));
    }

    #[test]
    fn the_controls_stay_under_the_pointer_and_while_paused() {
        let t0 = Instant::now();
        let mut rule = Rule::new(t0);
        rule.held(true, t0);
        assert!(!rule.tick(t0 + Duration::from_secs(60)), "held by the pointer");
        rule.held(false, t0 + Duration::from_secs(60));
        assert!(
            !rule.tick(t0 + Duration::from_secs(61)),
            "the rest counts from the pointer leaving"
        );
        assert!(rule.tick(t0 + Duration::from_secs(63)));
        rule.paused(true, t0 + Duration::from_secs(64));
        assert!(rule.shown(), "pausing brings them back");
        assert!(!rule.tick(t0 + Duration::from_secs(600)), "paused: they stay");
        rule.paused(false, t0 + Duration::from_secs(600));
        assert!(rule.tick(t0 + Duration::from_secs(603)));
    }

    #[test]
    fn the_keys_of_the_page() {
        use gtk::gdk::Key;
        assert_eq!(key_action(Key::space), Some(Action::PlayPause));
        assert_eq!(key_action(Key::Left), Some(Action::Back));
        assert_eq!(key_action(Key::Right), Some(Action::Forward));
        assert_eq!(key_action(Key::Up), Some(Action::VolumeUp));
        assert_eq!(key_action(Key::Down), Some(Action::VolumeDown));
        assert_eq!(key_action(Key::F11), Some(Action::Fullscreen));
        assert_eq!(key_action(Key::f), Some(Action::Fullscreen));
        assert_eq!(key_action(Key::Escape), Some(Action::Leave));
        assert_eq!(key_action(Key::a), None);
    }
}
