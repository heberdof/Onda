//! The device's own volume: the playback volume control of the card's mixer (what `alsamixer` moves),
//! which scales the level in the card and does not change the bits written to it.
//!
//! Finding the control reads the card's control interface only: no device is opened for sound and
//! nothing is changed while looking. Nothing here sets a level unless the caller asks for one.

use crate::device::{card_by_id, card_of};

/// A control that cannot be read or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixerError(pub String);

impl std::fmt::Display for MixerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MixerError {}

/// One playback volume control, in its own whole steps (the raw numbers of the card's mixer).
pub trait Control {
    /// The lowest and the highest raw value.
    fn range(&self) -> (i64, i64);
    fn get(&mut self) -> Result<i64, MixerError>;
    fn set(&mut self, raw: i64) -> Result<(), MixerError>;
}

/// How many steps of the control one "step up" or "step down" is a part of: a twentieth of its range,
/// and never less than one of the control's own steps.
const STEPS_PER_RANGE: i64 = 20;

/// A device's volume as a number from 0 to 1, over the control's own steps.
pub struct Volume {
    control: Box<dyn Control>,
    low: i64,
    high: i64,
}

impl Volume {
    /// `None` for a control that has nothing to move (one step only).
    pub fn new(control: Box<dyn Control>) -> Option<Self> {
        let (low, high) = control.range();
        (high > low).then_some(Self { control, low, high })
    }

    fn fraction(&self, raw: i64) -> f64 {
        (raw.clamp(self.low, self.high) - self.low) as f64 / (self.high - self.low) as f64
    }

    /// The level now, as the device says it.
    pub fn level(&mut self) -> Result<f64, MixerError> {
        let raw = self.control.get()?;
        Ok(self.fraction(raw))
    }

    /// Moves to the control's step nearest `level` (0 to 1) and says the level it reached.
    pub fn set_level(&mut self, level: f64) -> Result<f64, MixerError> {
        let level = if level.is_nan() {
            0.0
        } else {
            level.clamp(0.0, 1.0)
        };
        let raw = self.low + (level * (self.high - self.low) as f64).round() as i64;
        self.control.set(raw)?;
        Ok(self.fraction(raw))
    }

    /// One step up or down from where the device is now, and the level it reached. Never more than
    /// one step, and never past the ends.
    pub fn step(&mut self, up: bool) -> Result<f64, MixerError> {
        let size = ((self.high - self.low) / STEPS_PER_RANGE).max(1);
        let now = self.control.get()?.clamp(self.low, self.high);
        let raw = if up {
            (now + size).min(self.high)
        } else {
            (now - size).max(self.low)
        };
        if raw != now {
            self.control.set(raw)?;
        }
        Ok(self.fraction(raw))
    }
}

/// What the finder knows of a mixer element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub index: u32,
    /// Whether it has a playback volume with more than one step.
    pub moves: bool,
}

/// The control that belongs to the output of the card: the one element with a playback volume. With
/// several (a card with a master and a pcm control, a speaker and a headphone control) which of them
/// is the output cannot be told from the mixer alone, so none is picked.
pub fn pick(elements: &[Element]) -> Option<usize> {
    let mut with_volume = elements.iter().enumerate().filter(|(_, element)| element.moves);
    let (at, _) = with_volume.next()?;
    with_volume.next().is_none().then_some(at)
}

struct Selem {
    mixer: alsa::mixer::Mixer,
    id: alsa::mixer::SelemId,
}

impl Selem {
    fn with<T>(
        &self,
        then: impl FnOnce(&alsa::mixer::Selem) -> Result<T, alsa::Error>,
    ) -> Result<T, MixerError> {
        let selem = self
            .mixer
            .find_selem(&self.id)
            .ok_or_else(|| MixerError("the control is gone".into()))?;
        then(&selem).map_err(|e| MixerError(e.to_string()))
    }
}

impl Control for Selem {
    fn range(&self) -> (i64, i64) {
        self.with(|s| Ok(s.get_playback_volume_range())).unwrap_or((0, 0))
    }

    fn get(&mut self) -> Result<i64, MixerError> {
        // a mixer reads what the card says at the moment it is asked for events
        let _ = self.mixer.handle_events();
        self.with(|s| s.get_playback_volume(alsa::mixer::SelemChannelId::FrontLeft))
    }

    fn set(&mut self, raw: i64) -> Result<(), MixerError> {
        self.with(|s| s.set_playback_volume_all(raw))
    }
}

/// The volume control of the output a device name points at (`hw:CARD=<id>,DEV=<n>` and its kin), if
/// there is exactly one it can be sure of. Reads the card's mixer only.
pub fn find(device: &str) -> Option<Volume> {
    let card = card_of(device, card_by_id)?;
    let mixer = alsa::mixer::Mixer::new(&format!("hw:{card}"), false).ok()?;
    let mut ids = Vec::new();
    let mut elements = Vec::new();
    for selem in mixer.iter().filter_map(alsa::mixer::Selem::new) {
        let id = selem.get_id();
        let (low, high) = selem.get_playback_volume_range();
        elements.push(Element {
            name: id.get_name().unwrap_or_default().to_owned(),
            index: id.get_index(),
            moves: selem.has_playback_volume() && high > low,
        });
        ids.push(id);
    }
    let id = ids.swap_remove(pick(&elements)?);
    Volume::new(Box::new(Selem { mixer, id }))
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use super::*;

    /// A control the test makes: a number in a cell, and every write it is given.
    struct Invented {
        range: (i64, i64),
        now: Rc<RefCell<i64>>,
        writes: Rc<RefCell<Vec<i64>>>,
    }

    impl Control for Invented {
        fn range(&self) -> (i64, i64) {
            self.range
        }
        fn get(&mut self) -> Result<i64, MixerError> {
            Ok(*self.now.borrow())
        }
        fn set(&mut self, raw: i64) -> Result<(), MixerError> {
            assert!(
                (self.range.0..=self.range.1).contains(&raw),
                "{raw} is outside the control"
            );
            self.writes.borrow_mut().push(raw);
            *self.now.borrow_mut() = raw;
            Ok(())
        }
    }

    fn invented(range: (i64, i64), now: i64) -> (Volume, Rc<RefCell<i64>>, Rc<RefCell<Vec<i64>>>) {
        let now = Rc::new(RefCell::new(now));
        let writes: Rc<RefCell<Vec<i64>>> = Rc::default();
        let control = Invented {
            range,
            now: now.clone(),
            writes: writes.clone(),
        };
        (Volume::new(Box::new(control)).unwrap(), now, writes)
    }

    fn element(name: &str, moves: bool) -> Element {
        Element {
            name: name.into(),
            index: 0,
            moves,
        }
    }

    #[test]
    fn the_level_is_read_in_the_control_own_steps_and_looking_writes_nothing() {
        let (mut volume, _, writes) = invented((0, 64), 16);
        assert_eq!(volume.level().unwrap(), 0.25);
        assert_eq!(volume.level().unwrap(), 0.25);
        assert!(writes.borrow().is_empty());
        let (mut shifted, ..) = invented((-20, 20), 0);
        assert_eq!(shifted.level().unwrap(), 0.5);
    }

    #[test]
    fn a_level_goes_to_the_nearest_step_and_never_outside_the_control() {
        let (mut volume, now, _) = invented((0, 10), 0);
        assert_eq!(volume.set_level(0.34).unwrap(), 0.3);
        assert_eq!(*now.borrow(), 3);
        assert_eq!(volume.set_level(7.0).unwrap(), 1.0);
        assert_eq!(volume.set_level(-1.0).unwrap(), 0.0);
        assert_eq!(volume.set_level(f64::NAN).unwrap(), 0.0);
    }

    #[test]
    fn a_step_moves_one_step_at_most_from_wherever_the_device_is() {
        for (range, size) in [((0, 10), 1), ((0, 64), 3), ((0, 255), 12), ((-37, 150), 9)] {
            for start in range.0..=range.1 {
                for up in [true, false] {
                    let (mut volume, now, writes) = invented(range, start);
                    volume.step(up).unwrap();
                    let moved = (*now.borrow() - start).abs();
                    assert!(moved <= size, "{range:?} from {start}: moved {moved}");
                    assert!(writes.borrow().len() <= 1);
                    assert!((range.0..=range.1).contains(&*now.borrow()));
                    // up never lowers it, down never raises it
                    assert!(if up {
                        *now.borrow() >= start
                    } else {
                        *now.borrow() <= start
                    });
                }
            }
        }
        // at an end nothing is written at all
        let (mut volume, _, writes) = invented((0, 40), 40);
        assert_eq!(volume.step(true).unwrap(), 1.0);
        assert!(writes.borrow().is_empty());
        // and a device changed from outside is followed, not overwritten from a memory
        let (mut volume, now, _) = invented((0, 40), 10);
        *now.borrow_mut() = 30;
        assert_eq!(volume.step(false).unwrap(), 0.7);
    }

    #[test]
    fn a_control_with_one_step_is_no_volume() {
        let control = Invented {
            range: (5, 5),
            now: Rc::default(),
            writes: Rc::default(),
        };
        assert!(Volume::new(Box::new(control)).is_none());
    }

    #[test]
    fn one_element_with_a_volume_is_the_control_and_several_or_none_pick_nothing() {
        assert_eq!(pick(&[element("Speaker", true)]), Some(0));
        // switches and enumerations do not count
        assert_eq!(
            pick(&[element("Auto-Mute Mode", false), element("PCM", true)]),
            Some(1)
        );
        assert_eq!(pick(&[element("Master", true), element("PCM", true)]), None);
        let mut second = element("PCM", true);
        second.index = 1;
        assert_eq!(pick(&[element("PCM", true), second]), None);
        assert_eq!(pick(&[element("IEC958", false)]), None);
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn names_that_are_no_card_of_the_sound_library_have_no_control() {
        // names the sound library is never asked about (no card is named): nothing is opened
        for name in ["test_file", "null", "default", "hw:", "file:/tmp/x"] {
            assert!(find(name).is_none(), "{name}");
        }
    }
}
