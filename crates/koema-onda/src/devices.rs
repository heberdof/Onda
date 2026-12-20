//! The devices the settings page offers for the exclusive mode: the ones the sound library lists,
//! and the one the settings file names when the list does not hold it (unplugged, or a name written
//! by hand). Listing never opens a device and never asks one what it accepts.

use onda_exclusivo::{Capabilities, Kind, Listed};

use crate::{
    i18n::{fill, gettext},
    signal::khz,
};

/// One line of the list on the settings page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The name ALSA opens (`hw:CARD=<id>,DEV=<n>`), as the settings file keeps it.
    pub name: String,
    /// The name to show.
    pub label: String,
    pub kind: Option<Kind>,
    /// Whether the sound library lists it now. A device named in the file and not listed stays in
    /// the list, as what the file says.
    pub found: bool,
    /// Whether it is the device of the settings file.
    pub chosen: bool,
}

/// The rows to show: what was listed, in its order, then the chosen device when it is not among them.
pub fn rows(listed: &[Listed], chosen: Option<&str>) -> Vec<Row> {
    let mut rows: Vec<Row> = listed
        .iter()
        .map(|device| Row {
            name: device.name.clone(),
            label: device.label.clone(),
            kind: device.kind,
            found: true,
            chosen: chosen == Some(device.name.as_str()),
        })
        .collect();
    if let Some(name) = chosen.filter(|name| !listed.iter().any(|device| device.name == *name)) {
        rows.push(Row {
            name: name.to_owned(),
            label: name.to_owned(),
            kind: None,
            found: false,
            chosen: true,
        });
    }
    rows
}

/// What a device is, in words, when that is known.
pub fn kind_text(kind: Kind) -> String {
    match kind {
        Kind::Usb => gettext("USB"),
    }
}

/// What a device accepts, from what Onda learned when it opened it in this session: the most bits
/// and the highest rate it took, and native DSD where it declared it. `None` when it says nothing.
pub fn accepts_text(caps: &Capabilities) -> Option<String> {
    let bits = caps
        .samples
        .iter()
        .map(|sample| sample.bits())
        .max()
        .filter(|bits| *bits > 0);
    let rate = caps.rates.iter().max();
    let mut parts = Vec::new();
    match (bits, rate) {
        (Some(bits), Some(rate)) => parts.push(fill(
            gettext("até {} bits · {} kHz"),
            &[&bits.to_string(), &khz(*rate)],
        )),
        (Some(bits), None) => parts.push(fill(gettext("até {} bits"), &[&bits.to_string()])),
        (None, Some(rate)) => parts.push(fill(gettext("até {} kHz"), &[&khz(*rate)])),
        (None, None) => {}
    }
    if !caps.dsd.is_empty() {
        parts.push(gettext("DSD nativo"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use onda_exclusivo::{DsdLayout, Sample};

    use super::*;

    fn listed(name: &str, label: &str) -> Listed {
        Listed {
            name: name.into(),
            label: label.into(),
            kind: None,
        }
    }

    #[test]
    fn the_chosen_device_is_marked_and_one_the_list_lacks_stays_as_the_file_says() {
        let list = [
            listed("hw:CARD=One,DEV=0", "One"),
            listed("hw:CARD=Two,DEV=0", "Two"),
        ];
        let rows = rows(&list, Some("hw:CARD=Two,DEV=0"));
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].chosen && rows[1].chosen && rows.iter().all(|row| row.found));

        // a name the list does not hold is still there, marked as not found, and is the chosen one
        let rows = super::rows(&list, Some("test_file"));
        assert_eq!(rows.len(), 3);
        let last = &rows[2];
        assert_eq!(
            (last.name.as_str(), last.label.as_str()),
            ("test_file", "test_file")
        );
        assert!(last.chosen && !last.found);
        assert!(rows[..2].iter().all(|row| !row.chosen && row.found));

        // nothing chosen, nothing listed
        assert!(super::rows(&[], None).is_empty());
        assert!(super::rows(&list, None).iter().all(|row| !row.chosen));
    }

    #[test]
    fn what_a_device_accepts_is_said_only_when_it_is_known() {
        let caps = Capabilities {
            samples: vec![Sample::S16, Sample::S24],
            rates: vec![44100, 192000],
            channels: vec![2],
            dsd: vec![],
        };
        assert_eq!(accepts_text(&caps).as_deref(), Some("até 24 bits · 192 kHz"));
        let native = Capabilities {
            dsd: vec![DsdLayout::U32Be],
            ..caps
        };
        assert!(accepts_text(&native).unwrap().ends_with("DSD nativo"));
        assert_eq!(accepts_text(&Capabilities::default()), None);
    }
}
