//! Onda's own settings file, which the program reads at the start and writes when the person
//! chooses something on the settings page.
//!
//! It lives in a folder of Onda's own under the user's configuration folder: `onda/config.toml`.
//! Today it holds the device of the exclusive mode and, for each device, whether it takes DSD as DoP:
//!
//! ```toml
//! [exclusive]
//! # the ALSA name of the device that plays in the exclusive mode, as `hw:CARD=Audio,DEV=0`
//! device = "hw:CARD=Audio,DEV=0"
//!
//! # the choice about DoP is kept for each device; off unless written
//! [exclusive.devices."hw:CARD=Audio,DEV=0"]
//! dop = true
//! ```
//!
//! A file written by hand in the earlier form (`device` and a `dop` beside it) keeps working: that
//! `dop` is the choice of that device, and it moves under the device the first time the program
//! writes the file. With no device written the exclusive mode is not offered. A file that cannot be
//! read counts as no file when reading: nothing is ever played on a device the person did not name.
//!
//! The repeat and the shuffle of the player are kept in a table of their own, so that they come back
//! when Onda is opened again:
//!
//! ```toml
//! [playback]
//! repeat = "queue"   # "off", "queue" or "track"
//! shuffle = true
//! ```
//!
//! Writing keeps every key the program does not know, writes the whole file to a temporary file in
//! the same folder and renames it over the old one, and leaves a file it cannot understand exactly
//! as it was. Comments of a hand-written file are not kept: the keys are.

use std::{
    collections::BTreeMap,
    fmt,
    io::Write,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use toml::{Table, Value};

use crate::track::Repeat;

/// What the exclusive mode needs to know about the device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// The ALSA name of the device, as the person wrote it.
    pub device: Option<String>,
    /// Whether that device takes DSD as DoP.
    pub dop: bool,
}

#[derive(Deserialize, Default)]
struct File {
    #[serde(default)]
    exclusive: Section,
    #[serde(default)]
    playback: PlaybackSection,
}

#[derive(Deserialize, Default)]
struct PlaybackSection {
    repeat: Option<String>,
    shuffle: Option<bool>,
}

/// What the person chose for the repeat and the shuffle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Playback {
    pub repeat: Repeat,
    pub shuffle: bool,
}

impl Playback {
    /// Reads `[playback]` of `onda/config.toml` under `config_home`; what is missing or not understood
    /// is off.
    pub fn read(config_home: &Path) -> Playback {
        Playback::parse(&std::fs::read_to_string(file(config_home)).unwrap_or_default())
    }

    pub fn parse(text: &str) -> Playback {
        let section = toml::from_str::<File>(text).unwrap_or_default().playback;
        Playback {
            repeat: match section.repeat.as_deref() {
                Some("queue") => Repeat::Queue,
                Some("track") => Repeat::Track,
                _ => Repeat::Off,
            },
            shuffle: section.shuffle.unwrap_or(false),
        }
    }
}

/// Writes the repeat and the shuffle in the file, whole and safely like the rest of it.
pub fn save_playback(config_home: &Path, repeat: Repeat, shuffle: bool) -> Result<(), SaveError> {
    edit_table(config_home, "playback", |section| {
        let word = match repeat {
            Repeat::Off => "off",
            Repeat::Queue => "queue",
            Repeat::Track => "track",
        };
        section.insert("repeat".into(), Value::String(word.to_owned()));
        section.insert("shuffle".into(), Value::Boolean(shuffle));
        Ok(())
    })
    .map(|_| ())
}

#[derive(Deserialize, Default)]
struct Section {
    device: Option<String>,
    /// The earlier form: the choice of the device named beside it.
    dop: Option<bool>,
    #[serde(default)]
    devices: BTreeMap<String, Choice>,
}

#[derive(Deserialize, Default)]
struct Choice {
    #[serde(default)]
    dop: bool,
}

/// Why the file was not written. In none of these did the file change.
#[derive(Debug)]
pub enum SaveError {
    /// The existing file does not parse, or has a form the program does not write over.
    Unreadable,
    /// The program was not told where its settings are.
    NoFolder,
    /// The folder or the file could not be written.
    Write(std::io::Error),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Unreadable => f.write_str("the settings file cannot be understood"),
            SaveError::NoFolder => f.write_str("no settings folder"),
            SaveError::Write(error) => write!(f, "{error}"),
        }
    }
}

/// The folder of Onda's settings, inside the user's configuration folder `config_home`.
pub fn dir(config_home: &Path) -> PathBuf {
    config_home.join("onda")
}

fn file(config_home: &Path) -> PathBuf {
    dir(config_home).join("config.toml")
}

impl Settings {
    /// Reads `onda/config.toml` under `config_home`; a missing or unreadable file gives no device.
    pub fn read(config_home: &Path) -> Settings {
        let text = std::fs::read_to_string(file(config_home)).unwrap_or_default();
        Settings::parse(&text)
    }

    pub fn parse(text: &str) -> Settings {
        let file: File = toml::from_str(text).unwrap_or_default();
        let section = file.exclusive;
        // a blank name is no name
        let device = section
            .device
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty());
        let dop = device
            .as_ref()
            .is_some_and(|device| match section.devices.get(device) {
                Some(choice) => choice.dop,
                None => section.dop.unwrap_or(false),
            });
        Settings { device, dop }
    }
}

/// Whether `device` was marked as taking DoP in the file (the choice is kept for each device, so
/// this answers for one that is not the chosen one too).
pub fn remembered_dop(config_home: &Path, device: &str) -> bool {
    let text = std::fs::read_to_string(file(config_home)).unwrap_or_default();
    let file: File = toml::from_str(&text).unwrap_or_default();
    let section = file.exclusive;
    match section.devices.get(device) {
        Some(choice) => choice.dop,
        None => section.device.as_deref().map(str::trim) == Some(device) && section.dop.unwrap_or(false),
    }
}

/// Makes `name` the device of the exclusive mode in the file, and answers the settings as the file now
/// gives them. What the file held about the earlier device (its DoP choice, even one written in the
/// earlier form) stays with that device.
pub fn choose_device(config_home: &Path, name: &str) -> Result<Settings, SaveError> {
    edit(config_home, |section| {
        section.insert("device".into(), Value::String(name.to_owned()));
        Ok(())
    })
}

/// Sets whether the chosen device takes DoP. With no device chosen there is nothing to set.
pub fn set_dop(config_home: &Path, on: bool) -> Result<Settings, SaveError> {
    edit(config_home, |section| {
        let Some(device) = section
            .get("device")
            .and_then(Value::as_str)
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty())
        else {
            return Err(SaveError::Unreadable);
        };
        let devices = table_in(section, "devices")?;
        let entry = table_in(devices, &device)?;
        entry.insert("dop".into(), Value::Boolean(on));
        Ok(())
    })
}

/// The table under `key` of `table`, made when it is not there; what is there and is not a table is
/// not the file the program writes over.
fn table_in<'a>(table: &'a mut Table, key: &str) -> Result<&'a mut Table, SaveError> {
    table
        .entry(key.to_owned())
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .ok_or(SaveError::Unreadable)
}

/// Reads the file whole, lets `change` work on its `[exclusive]` table, and writes it back whole.
fn edit(
    config_home: &Path,
    change: impl FnOnce(&mut Table) -> Result<(), SaveError>,
) -> Result<Settings, SaveError> {
    edit_table(config_home, "exclusive", |section| {
        // the earlier form's `dop` is the choice of the device written beside it: it goes under that
        // device before anything else, so that another device never inherits it
        if let Some(device) = section
            .get("device")
            .and_then(Value::as_str)
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty())
            && let Some(Value::Boolean(old)) = section.get("dop").cloned()
        {
            section.remove("dop");
            let entry = table_in(table_in(section, "devices")?, &device)?;
            entry.entry("dop").or_insert(Value::Boolean(old));
        }
        change(section)
    })
}

/// Reads the file whole, lets `change` work on its table `name`, and writes it back whole.
fn edit_table(
    config_home: &Path,
    name: &str,
    change: impl FnOnce(&mut Table) -> Result<(), SaveError>,
) -> Result<Settings, SaveError> {
    let path = file(config_home);
    let mut root = match std::fs::read_to_string(&path) {
        Ok(text) => text.parse::<Table>().map_err(|_| SaveError::Unreadable)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Table::new(),
        // a file that cannot be read cannot be written over safely either
        Err(error) => return Err(SaveError::Write(error)),
    };
    let section = table_in(&mut root, name)?;
    change(section)?;
    let text = toml::to_string(&root).map_err(|_| SaveError::Unreadable)?;
    write_whole(&path, &text).map_err(SaveError::Write)?;
    Ok(Settings::parse(&text))
}

/// A temporary file in the same folder, then renamed over the real one: the file is the old one or the
/// new one, never half of either.
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)?;
    let temporary = folder.join("config.toml.new");
    let written = (|| {
        let mut out = std::fs::File::create(&temporary)?;
        out.write_all(text.as_bytes())?;
        out.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_device_and_dop_are_read_and_dop_is_off_unless_written() {
        let both = Settings::parse("[exclusive]\ndevice = \"hw:CARD=Audio,DEV=0\"\ndop = true\n");
        assert_eq!(both.device.as_deref(), Some("hw:CARD=Audio,DEV=0"));
        assert!(both.dop);
        let only_device = Settings::parse("[exclusive]\ndevice = \"hw:2\"\n");
        assert_eq!(only_device.device.as_deref(), Some("hw:2"));
        assert!(!only_device.dop);
        // the choice kept for the device wins over the earlier form
        let kept = Settings::parse(
            "[exclusive]\ndevice = \"hw:2\"\ndop = false\n[exclusive.devices.\"hw:2\"]\ndop = true\n",
        );
        assert!(kept.dop);
    }

    #[test]
    fn no_file_a_blank_name_or_broken_text_is_no_device() {
        for text in [
            "",
            "[exclusive]\n",
            "[exclusive]\ndevice = \"  \"\n",
            "this is not [toml",
            "[exclusive]\ndevice = 3\n",
        ] {
            assert_eq!(Settings::parse(text), Settings::default(), "{text:?}");
        }
        let nowhere = std::env::temp_dir().join("onda-no-such-config-folder");
        assert_eq!(Settings::read(&nowhere), Settings::default());
    }

    fn text(home: &Path) -> String {
        std::fs::read_to_string(file(home)).unwrap()
    }

    #[test]
    fn choosing_writes_the_file_whole_and_keeps_what_it_does_not_know() {
        let home = tempfile::tempdir().unwrap();
        // no folder, no file: both are made
        let first = choose_device(home.path(), "hw:CARD=One,DEV=0").unwrap();
        assert_eq!(first.device.as_deref(), Some("hw:CARD=One,DEV=0"));
        assert_eq!(Settings::read(home.path()), first);
        assert!(
            !dir(home.path()).join("config.toml.new").exists(),
            "no temporary file is left"
        );

        // what the file holds that Onda does not know stays, at the top and in the section
        std::fs::write(
            file(home.path()),
            "volume_step = 3\n[exclusive]\ndevice = \"hw:CARD=One,DEV=0\"\nnote = \"mine\"\n[library]\nfolders = [\"a\", \"b\"]\n",
        )
        .unwrap();
        choose_device(home.path(), "hw:CARD=Two,DEV=0").unwrap();
        let after: Table = text(home.path()).parse().unwrap();
        assert_eq!(after["volume_step"].as_integer(), Some(3));
        assert_eq!(after["exclusive"]["note"].as_str(), Some("mine"));
        assert_eq!(after["library"]["folders"].as_array().unwrap().len(), 2);
        assert_eq!(after["exclusive"]["device"].as_str(), Some("hw:CARD=Two,DEV=0"));
    }

    #[test]
    fn dop_is_kept_for_each_device_off_for_one_never_seen_and_the_earlier_form_is_that_devices_choice() {
        let home = tempfile::tempdir().unwrap();
        // a file by hand in the earlier form: device A takes DoP
        std::fs::create_dir_all(dir(home.path())).unwrap();
        std::fs::write(file(home.path()), "[exclusive]\ndevice = \"A\"\ndop = true\n").unwrap();
        assert!(Settings::read(home.path()).dop);
        assert!(remembered_dop(home.path(), "A"));
        // another device is chosen: it does not inherit A's choice, and A does not lose it
        let b = choose_device(home.path(), "B").unwrap();
        assert!(!b.dop, "a device never seen is off");
        assert!(
            remembered_dop(home.path(), "A"),
            "the first device keeps its choice"
        );
        assert!(!remembered_dop(home.path(), "B"));
        let table: Table = text(home.path()).parse().unwrap();
        assert!(
            table["exclusive"].get("dop").is_none(),
            "the earlier form moved under its device"
        );
        // B is turned on, then back to A: each keeps its own
        assert!(set_dop(home.path(), true).unwrap().dop);
        assert!(remembered_dop(home.path(), "B"));
        let a = choose_device(home.path(), "A").unwrap();
        assert!(a.dop);
        assert!(!set_dop(home.path(), false).unwrap().dop);
        assert!(!remembered_dop(home.path(), "A") && remembered_dop(home.path(), "B"));
    }

    #[test]
    fn a_device_the_list_does_not_hold_keeps_its_entry_and_dop_needs_a_device() {
        let home = tempfile::tempdir().unwrap();
        assert!(
            matches!(set_dop(home.path(), true), Err(SaveError::Unreadable)),
            "no device chosen"
        );
        assert!(!file(home.path()).exists(), "and nothing was written");
        choose_device(home.path(), "test_file").unwrap();
        set_dop(home.path(), true).unwrap();
        // choosing a listed one and coming back finds the unlisted device's entry as it was
        choose_device(home.path(), "hw:CARD=One,DEV=0").unwrap();
        assert!(remembered_dop(home.path(), "test_file"));
    }

    #[test]
    fn a_file_that_cannot_be_understood_or_written_is_left_exactly_as_it_was() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir(home.path())).unwrap();
        for broken in [
            "this is not [toml",
            "exclusive = 3\n",
            "[exclusive]\ndevice = \"A\"\ndop = true\ndevices = 4\n",
        ] {
            std::fs::write(file(home.path()), broken).unwrap();
            assert!(choose_device(home.path(), "B").is_err(), "{broken:?}");
            assert!(set_dop(home.path(), true).is_err(), "{broken:?}");
            assert_eq!(text(home.path()), broken, "{broken:?} stays as it was");
        }
        // a folder that cannot be made: a file is where the folder should be
        let blocked = tempfile::tempdir().unwrap();
        std::fs::write(dir(blocked.path()), b"in the way").unwrap();
        assert!(choose_device(blocked.path(), "B").is_err());
        assert_eq!(std::fs::read(dir(blocked.path())).unwrap(), b"in the way");
        // a folder that cannot be written in
        use std::os::unix::fs::PermissionsExt;
        let locked = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir(locked.path())).unwrap();
        std::fs::set_permissions(dir(locked.path()), std::fs::Permissions::from_mode(0o555)).unwrap();
        assert!(matches!(
            choose_device(locked.path(), "B"),
            Err(SaveError::Write(_))
        ));
        assert!(!file(locked.path()).exists());
        std::fs::set_permissions(dir(locked.path()), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}
