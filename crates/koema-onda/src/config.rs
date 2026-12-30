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
//! The order of the library's songs and the folders it is read from are in another. With no `folders` they are the
//! system's folders of music and of videos; an empty list is a library with no folder:
//!
//! ```toml
//! [library]
//! sort = "title"
//! folders = ["/media/disk/Music", "~/Songs"]
//! ```
//!
//! What is in that list and is no folder is not read, and stays written.
//!
//! Writing changes only what was chosen: every other key, the comments and the form of a hand-written file stay. The
//! whole file goes to a temporary file in the same folder (the one of the real file, where a link stands), with the
//! permissions of the old one, which is renamed over the old one. A file it cannot understand, or that is closed to
//! writing, is left exactly as it was.

use std::{
    fmt,
    hash::{BuildHasher, RandomState},
    io::Write,
    path::{Path, PathBuf},
};

use gio::prelude::*;
use toml_edit::{Array, DocumentMut, Item, Table, TableLike, Value};

use crate::{shelf::Order, track::Repeat};

/// What the exclusive mode needs to know about the device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// The ALSA name of the device, as the person wrote it.
    pub device: Option<String>,
    /// Whether that device takes DSD as DoP.
    pub dop: bool,
}

/// The table `name` of the file's text, empty when it is not there or is none. Each key of it is then read by itself:
/// a wrong value in one takes no other choice of the person with it.
fn section(text: &str, name: &str) -> Table {
    let root = text.parse::<DocumentMut>().unwrap_or_default().remove(name);
    root.and_then(|item| item.into_table().ok()).unwrap_or_default()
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
        Playback::of(&section(text, "playback"))
    }

    fn of(section: &dyn TableLike) -> Playback {
        Playback {
            repeat: match section.get("repeat").and_then(Item::as_str) {
                Some("queue") => Repeat::Queue,
                Some("track") => Repeat::Track,
                _ => Repeat::Off,
            },
            shuffle: section.get("shuffle").and_then(Item::as_bool).unwrap_or(false),
        }
    }
}

/// Writes the repeat and the shuffle in the file, whole and safely like the rest of it. The one that is already what the
/// file says is left as it is written there.
pub fn save_playback(config_home: &Path, repeat: Repeat, shuffle: bool) -> Result<(), SaveError> {
    edit_table(config_home, "playback", |section| {
        let word = match repeat {
            Repeat::Off => "off",
            Repeat::Queue => "queue",
            Repeat::Track => "track",
        };
        let old = Playback::of(section);
        if old.repeat != repeat {
            set(section, "repeat", word);
        }
        if old.shuffle != shuffle {
            set(section, "shuffle", shuffle);
        }
        Ok(())
    })
    .map(|_| ())
}

/// What the songs of the library are sorted by, as the person left it.
pub fn library_order(config_home: &Path) -> Order {
    let text = std::fs::read_to_string(file(config_home)).unwrap_or_default();
    let section = section(&text, "library");
    section
        .get("sort")
        .and_then(Item::as_str)
        .and_then(Order::of)
        .unwrap_or_default()
}

pub fn save_library_order(config_home: &Path, order: Order) -> Result<(), SaveError> {
    edit_table(config_home, "library", |section| {
        set(section, "sort", order.word());
        Ok(())
    })
    .map(|_| ())
}

/// The list of folders of the library.
#[derive(Debug, PartialEq)]
pub struct Folders {
    pub list: Vec<PathBuf>,
    /// Whether these are all: not when something else is written among them, which another Onda may know to be a folder.
    pub all: bool,
}

/// The folders the library is read from, as the person left them. None while they were never changed: then they are
/// those of the system. A list that is there and cannot be understood is an error, and never taken for one that is not;
/// what the rest of the file has wrong is nothing to it.
pub fn library_folders(config_home: &Path) -> Result<Option<Folders>, SaveError> {
    let root = read_whole(&file(config_home))?;
    let Some(section) = root.get("library") else {
        return Ok(None);
    };
    let section = section.as_table_like().ok_or(SaveError::Unreadable)?;
    let Some(list) = section.get("folders") else {
        return Ok(None);
    };
    let mut folders = Folders {
        list: Vec::new(),
        all: true,
    };
    for one in list.as_array().ok_or(SaveError::Unreadable)? {
        match folder_of(one.as_str()) {
            Some(folder) if !folders.list.contains(&folder) => folders.list.push(folder),
            Some(_) => {}
            None => folders.all = false,
        }
    }
    Ok(Some(folders))
}

/// Puts `folder` at the end of the list, which begins as the one of the `system`.
pub fn add_library_folder(config_home: &Path, system: &[PathBuf], folder: &Path) -> Result<(), SaveError> {
    edit_folders(config_home, system, |list| list.push(value_of(folder)))
}

/// Takes `folder` out of the list, which begins as the one of the `system`.
pub fn remove_library_folder(config_home: &Path, system: &[PathBuf], folder: &Path) -> Result<(), SaveError> {
    edit_folders(config_home, system, |list| {
        take_out(list, |one| folder_of(one.as_str()).as_deref() == Some(folder))
    })
}

/// Lets `change` work on the list as it is written: what Onda does not understand in it stays.
fn edit_folders(
    config_home: &Path,
    system: &[PathBuf],
    change: impl FnOnce(&mut Array),
) -> Result<(), SaveError> {
    edit_table(config_home, "library", |section| {
        let list = section.entry("folders").or_insert_with(|| {
            let folders: Array = system.iter().map(|folder| value_of(folder)).collect();
            toml_edit::value(folders)
        });
        change(list.as_array_mut().ok_or(SaveError::Unreadable)?);
        Ok(())
    })
    .map(|_| ())
}

/// A folder as the file has it: its path or, for a name that is not text, its address.
fn value_of(folder: &Path) -> String {
    match folder.to_str() {
        Some(text) => text.to_owned(),
        None => gio::File::for_path(folder).uri().into(),
    }
}

/// Takes out of the list what is `gone`. A comment written before or after it stays, with the one that comes next.
fn take_out(list: &mut Array, gone: impl Fn(&Value) -> bool) {
    let text =
        |raw: Option<&toml_edit::RawString>| raw.and_then(|raw| raw.as_str()).unwrap_or_default().to_owned();
    let opening = text(list.get(0).and_then(|one| one.decor().prefix()));
    let mut left = String::new();
    let mut at = 0;
    while let Some(one) = list.get_mut(at) {
        let (before, after) = (text(one.decor().prefix()), text(one.decor().suffix()));
        if gone(one) {
            left.extend([before, after].into_iter().filter(|around| around.contains('#')));
            list.remove(at);
        } else {
            if !left.is_empty() {
                one.decor_mut().set_prefix(std::mem::take(&mut left) + &before);
            }
            at += 1;
        }
    }
    // the first one stands where the first one stood
    if let Some(first) = list.get_mut(0)
        && opening.trim().is_empty()
        && text(first.decor().prefix()).trim().is_empty()
    {
        first.decor_mut().set_prefix(opening);
    }
    if !left.is_empty() {
        let end = text(Some(list.trailing()));
        list.set_trailing(left + &end);
    }
}

/// The folder written there, if it is one. It may be written from the home (`~/`); what else is no whole path is given
/// as it is, and is no place to look at.
fn folder_of(written: Option<&str>) -> Option<PathBuf> {
    let word = written.filter(|word| !word.is_empty())?;
    if let Some(inside) = word.strip_prefix("~/") {
        return Some(glib::home_dir().join(inside));
    }
    let address = word
        .starts_with("file://")
        .then(|| gio::File::for_uri(word).path());
    Some(address.flatten().unwrap_or_else(|| word.into()))
}

/// The device written there; a blank name is no name.
fn device_of(section: &dyn TableLike) -> Option<String> {
    let name = section.get("device")?.as_str()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Whether `device` takes DoP: its own choice or, with none kept, the earlier form's, which is of the device beside it.
fn dop_of(section: &dyn TableLike, device: &str) -> bool {
    let kept = section.get("devices").and_then(|devices| devices.get(device));
    let dop = match kept {
        Some(choice) => choice.get("dop"),
        None if device_of(section).as_deref() == Some(device) => section.get("dop"),
        None => None,
    };
    dop.and_then(Item::as_bool).unwrap_or(false)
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

/// The settings file.
pub fn file(config_home: &Path) -> PathBuf {
    dir(config_home).join("config.toml")
}

impl Settings {
    /// Reads `onda/config.toml` under `config_home`; a missing or unreadable file gives no device.
    pub fn read(config_home: &Path) -> Settings {
        let text = std::fs::read_to_string(file(config_home)).unwrap_or_default();
        Settings::parse(&text)
    }

    pub fn parse(text: &str) -> Settings {
        let section = section(text, "exclusive");
        let device = device_of(&section);
        let dop = device.as_ref().is_some_and(|device| dop_of(&section, device));
        Settings { device, dop }
    }
}

/// Whether `device` was marked as taking DoP in the file (the choice is kept for each device, so
/// this answers for one that is not the chosen one too).
pub fn remembered_dop(config_home: &Path, device: &str) -> bool {
    let text = std::fs::read_to_string(file(config_home)).unwrap_or_default();
    dop_of(&section(&text, "exclusive"), device)
}

/// Makes `name` the device of the exclusive mode in the file, and answers the settings as the file now
/// gives them. What the file held about the earlier device (its DoP choice, even one written in the
/// earlier form) stays with that device.
pub fn choose_device(config_home: &Path, name: &str) -> Result<Settings, SaveError> {
    edit(config_home, |section| {
        set(section, "device", name);
        Ok(())
    })
}

/// Sets whether the chosen device takes DoP. With no device chosen there is nothing to set.
pub fn set_dop(config_home: &Path, on: bool) -> Result<Settings, SaveError> {
    edit(config_home, |section| {
        let Some(device) = device_of(section) else {
            return Err(SaveError::Unreadable);
        };
        let devices = table_in(section, "devices")?;
        set(table_in(devices, &device)?, "dop", on);
        Ok(())
    })
}

/// Puts `value` under `key`. What is written around the old one, as a comment in its line, stays.
fn set(table: &mut dyn TableLike, key: &str, value: impl Into<Value>) {
    let mut value = value.into();
    match table.get_mut(key).and_then(Item::as_value_mut) {
        Some(old) => {
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None => {
            table.insert(key, value.into());
        }
    }
}

/// The table under `key` of `table`, made when it is not there; what is there and is not a table is
/// not the file the program writes over.
fn table_in<'a>(table: &'a mut dyn TableLike, key: &str) -> Result<&'a mut dyn TableLike, SaveError> {
    if !table.contains_key(key) {
        let mut new = Table::new();
        // with nothing but tables in it, it has no line of its own
        new.set_implicit(true);
        table.insert(key, new.into());
    }
    table
        .get_mut(key)
        .and_then(Item::as_table_like_mut)
        .ok_or(SaveError::Unreadable)
}

/// Reads the file whole, lets `change` work on its `[exclusive]` table, and writes it back whole.
fn edit(
    config_home: &Path,
    change: impl FnOnce(&mut dyn TableLike) -> Result<(), SaveError>,
) -> Result<Settings, SaveError> {
    edit_table(config_home, "exclusive", |section| {
        // the earlier form's `dop` is the choice of the device written beside it: it goes under that
        // device before anything else, so that another device never inherits it
        if let Some(device) = device_of(section)
            && section.get("dop").is_some_and(Item::is_bool)
        {
            let above = section.key("dop").map(|key| key.leaf_decor().clone());
            let old = section.remove("dop");
            let entry = table_in(table_in(section, "devices")?, &device)?;
            if let (Some(old), false) = (old, entry.contains_key("dop")) {
                // with the comments that are above it and in its line
                entry.insert("dop", old);
                if let (Some(mut key), Some(above)) = (entry.key_mut("dop"), above) {
                    *key.leaf_decor_mut() = above;
                }
            }
        }
        change(section)
    })
}

/// Reads the file whole, lets `change` work on its table `name`, and writes it back whole.
fn edit_table(
    config_home: &Path,
    name: &str,
    change: impl FnOnce(&mut dyn TableLike) -> Result<(), SaveError>,
) -> Result<Settings, SaveError> {
    let path = file(config_home);
    let mut root = read_whole(&path)?;
    let end = root.trailing().as_str().unwrap_or_default().to_owned();
    if !root.contains_key(name) && !end.is_empty() {
        // a new table goes under the comments at the end of the file, and not over them
        let mut new = Table::new();
        new.decor_mut()
            .set_prefix(end.trim_end_matches('\n').to_owned() + "\n");
        root.insert(name, new.into());
        root.set_trailing("");
    }
    change(table_in(root.as_table_mut(), name)?)?;
    let text = root.to_string();
    // the person's file is never changed for one that cannot be read
    if text.parse::<DocumentMut>().is_err() {
        return Err(SaveError::Unreadable);
    }
    write_whole(&path, &text).map_err(SaveError::Write)?;
    Ok(Settings::parse(&text))
}

/// All that is in the file; nothing if there is no file. A link that leads nowhere, in its place or on the way to it, is
/// not that: the file may be on a disk that is away.
fn read_whole(path: &Path) -> Result<DocumentMut, SaveError> {
    match std::fs::read_to_string(path) {
        Ok(text) => text.parse().map_err(|_| SaveError::Unreadable),
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound && !path.ancestors().any(leads_nowhere) =>
        {
            Ok(DocumentMut::new())
        }
        // a file that cannot be read cannot be written over safely either
        Err(error) => Err(SaveError::Write(error)),
    }
}

fn leads_nowhere(path: &Path) -> bool {
    path.is_symlink() && !path.exists()
}

/// A temporary file in the same folder, then renamed over the real one: the file is the old one or the
/// new one, never half of either. Where a link stands in its place, the real one is what the link gives.
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    let real = path.canonicalize();
    let path = real.as_deref().unwrap_or(path);
    let folder = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)?;
    // the new name would go over a file the person closed to writing: that one is asked first, and nothing goes into it
    if let Err(error) = std::fs::OpenOptions::new().append(true).open(path)
        && error.kind() == std::io::ErrorKind::PermissionDenied
    {
        return Err(error);
    }
    // the folder may be one of the person's: no file that is there is written over
    let temporary = folder.join(format!(".onda-config-{:016x}", RandomState::new().hash_one(text)));
    let mut out = std::fs::File::create_new(&temporary)?;
    let written = (|| {
        if let Ok(old) = std::fs::metadata(path) {
            let old = old.permissions();
            // (asked for only where it is another: not every disk lets them be changed)
            if out.metadata()?.permissions() != old {
                out.set_permissions(old)?;
            }
        }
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
    fn the_order_of_the_library_is_kept_beside_the_rest_and_a_strange_one_is_by_title() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(library_order(home.path()), Order::Title);
        save_playback(home.path(), Repeat::Queue, true).unwrap();
        save_library_order(home.path(), Order::Added).unwrap();
        assert_eq!(library_order(home.path()), Order::Added);
        assert!(Playback::read(home.path()).shuffle);
        std::fs::write(file(home.path()), "[library]\nsort = \"colour\"\n").unwrap();
        assert_eq!(library_order(home.path()), Order::Title);
    }

    /// A settings file with this in it.
    fn written(text: &str) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir(home.path())).unwrap();
        std::fs::write(file(home.path()), text).unwrap();
        home
    }

    fn folders(home: &tempfile::TempDir) -> Option<Vec<PathBuf>> {
        library_folders(home.path()).unwrap().map(|folders| folders.list)
    }

    #[test]
    fn the_folders_of_the_library_are_kept_beside_the_rest_and_a_file_without_them_still_counts() {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(folders(&tempfile::tempdir().unwrap()), None);
        // as an earlier Onda left it, with a key that nobody knows
        let home = written(
            "strange = 1\n[exclusive]\ndevice = \"hw:2\"\ndop = true\n[playback]\nshuffle = true\n\
             [library]\nsort = \"added\"\nother = \"x\"\n",
        );
        assert_eq!(folders(&home), None);
        // a name that is not text, one that looks like an address, and one with a sign of the file's own form
        let odd = Path::new(std::ffi::OsStr::from_bytes(b"/media/m\xfasica 100%"));
        let all = [odd.to_owned(), "/media/a%20b".into(), "/media/\"c\"".into()];
        // the first one comes after those of the system
        let system = [PathBuf::from("/media/Music"), "/media/Videos".into()];
        for folder in &all {
            add_library_folder(home.path(), &system, folder).unwrap();
        }
        assert_eq!(folders(&home).unwrap(), [&system[..], &all].concat());
        for folder in &system {
            remove_library_folder(home.path(), &system, folder).unwrap();
        }
        assert_eq!(folders(&home).unwrap(), all);
        assert_eq!(library_order(home.path()), Order::Added);
        assert!(Settings::read(home.path()).dop && Playback::read(home.path()).shuffle);
        let text = std::fs::read_to_string(file(home.path())).unwrap();
        assert!(
            text.contains("strange = 1") && text.contains("other = \"x\""),
            "{text}"
        );
        // none left is not the same as never changed
        for folder in &all {
            remove_library_folder(home.path(), &system, folder).unwrap();
        }
        assert_eq!(folders(&home).unwrap(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_wrong_value_elsewhere_in_the_file_does_not_take_the_folders_with_it() {
        for wrong in [
            "[playback]\nshuffle = \"sim\"",
            "[library]\nsort = 3",
            "[exclusive]\ndevice = [1]",
        ] {
            let list = "folders = [\"/media/a\", \"/media/b\"]";
            let text = if wrong.starts_with("[library]") {
                format!("{wrong}\n{list}\n")
            } else {
                format!("{wrong}\n[library]\n{list}\n")
            };
            let home = written(&text);
            assert_eq!(folders(&home).unwrap().len(), 2, "{wrong}");
            add_library_folder(home.path(), &["/media/Music".into()], Path::new("/media/c")).unwrap();
            let now = folders(&home).unwrap();
            assert_eq!(
                now,
                ["/media/a", "/media/b", "/media/c"].map(PathBuf::from),
                "{wrong}"
            );
        }
    }

    #[test]
    fn a_list_that_is_not_understood_is_an_error_and_is_not_written_over() {
        for text in [
            "[library]\nfolders = \"/media/a\"\n",
            "[library]\nfolders = { a = 1 }\n",
            "library = 3\n",
            "this is not [toml",
        ] {
            let home = written(text);
            let unreadable = |result: Result<(), SaveError>| matches!(result, Err(SaveError::Unreadable));
            assert!(unreadable(library_folders(home.path()).map(|_| ())), "{text}");
            let folder = Path::new("/media/a");
            assert!(unreadable(add_library_folder(home.path(), &[], folder)), "{text}");
            assert!(
                unreadable(remove_library_folder(home.path(), &[], folder)),
                "{text}"
            );
            assert_eq!(std::fs::read_to_string(file(home.path())).unwrap(), text);
        }
    }

    #[test]
    fn what_is_no_folder_in_the_list_stays_written_until_it_is_taken_out() {
        let home =
            written("[library]\nfolders = [\"/media/a\", 3, \"songs\", \"\", \"/media/a/\", \"~/Rio\"]\n");
        let rio = glib::home_dir().join("Rio");
        assert_eq!(
            folders(&home).unwrap(),
            ["/media/a".into(), "songs".into(), rio.clone()]
        );
        add_library_folder(home.path(), &[], Path::new("/media/b")).unwrap();
        let list = || {
            let text = std::fs::read_to_string(file(home.path())).unwrap();
            text.parse::<DocumentMut>().unwrap()["library"]["folders"]
                .to_string()
                .trim()
                .to_owned()
        };
        assert_eq!(
            list(),
            r#"["/media/a", 3, "songs", "", "/media/a/", "~/Rio", "/media/b"]"#
        );
        // one written twice goes twice
        for folder in ["/media/a".into(), "songs".into(), rio] {
            remove_library_folder(home.path(), &[], &folder).unwrap();
        }
        assert_eq!(list(), r#"[3, "", "/media/b"]"#);
    }

    #[test]
    fn a_link_that_leads_nowhere_is_not_taken_for_no_file() {
        let folder = Path::new("/media/a");
        for on_the_way in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let link = if on_the_way {
                dir(home.path())
            } else {
                std::fs::create_dir_all(dir(home.path())).unwrap();
                file(home.path())
            };
            std::os::unix::fs::symlink(home.path().join("away"), &link).unwrap();
            assert!(matches!(library_folders(home.path()), Err(SaveError::Write(_))));
            assert!(matches!(
                add_library_folder(home.path(), &[], folder),
                Err(SaveError::Write(_))
            ));
            assert!(link.is_symlink() && !link.exists());
        }
    }

    #[test]
    fn writing_the_file_takes_no_other_file_of_its_folder() {
        for linked in [false, true] {
            let home = written("");
            let kept = tempfile::tempdir().unwrap();
            let folder = if linked {
                let real = kept.path().join("settings.toml");
                std::fs::rename(file(home.path()), &real).unwrap();
                std::os::unix::fs::symlink(&real, file(home.path())).unwrap();
                kept.path().to_owned()
            } else {
                dir(home.path())
            };
            std::fs::write(folder.join("config.toml.new"), "of the person").unwrap();
            add_library_folder(home.path(), &[], Path::new("/media/a")).unwrap();
            let others = std::fs::read_to_string(folder.join("config.toml.new")).unwrap();
            assert_eq!(others, "of the person");
            assert_eq!(
                std::fs::read_dir(&folder).unwrap().count(),
                2,
                "nothing is left beside them"
            );
        }
        // one that cannot be put in its place is taken away
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join("a/b")).unwrap();
        assert!(write_whole(&home.path().join("a"), "x").is_err());
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 1);
    }

    #[test]
    fn the_permissions_of_the_file_are_kept() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let home = written("");
        for kept in [0o600, 0o640, 0o664] {
            std::fs::set_permissions(file(home.path()), std::fs::Permissions::from_mode(kept)).unwrap();
            add_library_folder(home.path(), &[], Path::new("/media/a")).unwrap();
            assert_eq!(mode(&file(home.path())), kept);
        }
        // a new one is as any other file made there
        let home = tempfile::tempdir().unwrap();
        add_library_folder(home.path(), &[], Path::new("/media/a")).unwrap();
        let other = dir(home.path()).join("other");
        std::fs::write(&other, "").unwrap();
        assert_eq!(mode(&file(home.path())), mode(&other));
    }

    #[test]
    fn a_wrong_value_takes_no_other_choice_with_it() {
        let right = [
            ("exclusive", "device", "\"hw:2\""),
            ("exclusive", "dop", "true"),
            ("playback", "repeat", "\"queue\""),
            ("playback", "shuffle", "true"),
            ("library", "sort", "\"added\""),
        ];
        for (_, wrong, _) in right {
            let mut text = String::new();
            for table in ["exclusive", "playback", "library"] {
                text += &format!("[{table}]\n");
                for (_, key, value) in right.iter().filter(|one| one.0 == table) {
                    text += &format!("{key} = {}\n", if *key == wrong { "[3]" } else { value });
                }
            }
            let home = written(&text);
            let settings = Settings::read(home.path());
            assert_eq!(settings.device.is_some(), wrong != "device", "{wrong}");
            assert_eq!(settings.dop, !["device", "dop"].contains(&wrong), "{wrong}");
            let playback = Playback::read(home.path());
            assert_eq!(playback.repeat == Repeat::Queue, wrong != "repeat", "{wrong}");
            assert_eq!(playback.shuffle, wrong != "shuffle", "{wrong}");
            assert_eq!(
                library_order(home.path()) == Order::Added,
                wrong != "sort",
                "{wrong}"
            );
        }
        // a table that is none, and a device whose choice is none
        let home = written(
            "library = 3\n[playback]\nshuffle = true\n[exclusive]\ndevice = \"A\"\n\
             [exclusive.devices]\nA = { dop = true }\nB = 3\n",
        );
        assert!(Playback::read(home.path()).shuffle);
        assert!(Settings::read(home.path()).dop && !remembered_dop(home.path(), "B"));
    }

    #[test]
    fn writing_the_repeat_leaves_a_shuffle_it_did_not_change() {
        let home = written("[playback]\nrepeat = 3\nshuffle = true\n");
        let read = Playback::read(home.path());
        save_playback(home.path(), Repeat::Queue, read.shuffle).unwrap();
        let now = Playback::read(home.path());
        assert!(now.shuffle && now.repeat == Repeat::Queue);
        // one that is not understood is the person's to put right
        let home = written("[playback]\nshuffle = \"sim\"\n");
        save_playback(home.path(), Repeat::Queue, false).unwrap();
        assert!(text(home.path()).contains("shuffle = \"sim\""));
        save_playback(home.path(), Repeat::Queue, true).unwrap();
        assert!(Playback::read(home.path()).shuffle);
        save_playback(home.path(), Repeat::Off, false).unwrap();
        assert_eq!(Playback::read(home.path()), Playback::default());
    }

    #[test]
    fn a_file_that_is_only_to_be_read_is_not_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let before = "[playback]\nshuffle = true\n";
        let home = written(before);
        std::fs::set_permissions(file(home.path()), std::fs::Permissions::from_mode(0o444)).unwrap();
        assert!(matches!(
            choose_device(home.path(), "A"),
            Err(SaveError::Write(why)) if why.kind() == std::io::ErrorKind::PermissionDenied
        ));
        assert_eq!(text(home.path()), before);
        assert_eq!(std::fs::read_dir(dir(home.path())).unwrap().count(), 1);
    }

    /// Each choice, written in the file `before`, gives this one.
    fn writes(before: &str, choose: impl Fn(&Path) -> bool, after: &str) {
        let home = written(before);
        assert!(choose(home.path()), "{before}");
        assert_eq!(text(home.path()), after);
    }

    #[test]
    fn writing_a_choice_keeps_the_comments_and_the_form_of_the_file() {
        let file = "# my settings\n\nzebra   =  1 # of another program\nant = 'x'\n\n\
                    # how it plays\n[playback]\nshuffle = false   # not today\nrepeat = \"off\"  # nor this\n\n\
                    [exclusive] # the card\n# the one on the desk\ndevice = 'A'   # old\nnote = 1\n\n\
                    [exclusive.devices.A]\ndop = false # it says no\n\n\
                    [library]\nsort = \"title\" # by name\n# the end\n";
        writes(file, |_| true, file);
        let with = |old: &str, new: &str| {
            assert_eq!(file.matches(old).count(), 1);
            file.replace(old, new)
        };
        writes(
            file,
            |home| save_playback(home, Repeat::Track, false).is_ok(),
            &with("\"off\"", "\"track\""),
        );
        writes(
            file,
            |home| save_playback(home, Repeat::Off, true).is_ok(),
            &with("shuffle = false", "shuffle = true"),
        );
        writes(
            file,
            |home| save_library_order(home, Order::Added).is_ok(),
            &with("\"title\"", "\"added\""),
        );
        writes(
            file,
            |home| choose_device(home, "B").is_ok(),
            &with("'A'", "\"B\""),
        );
        writes(
            file,
            |home| set_dop(home, true).unwrap().dop,
            &with("dop = false", "dop = true"),
        );
        writes(
            file,
            |home| add_library_folder(home, &["/m".into()], Path::new("/n")).is_ok(),
            &with("by name\n", "by name\nfolders = [\"/m\", \"/n\"]\n"),
        );
    }

    #[test]
    fn a_choice_is_written_whatever_the_form_of_its_table() {
        // tables in one line and names with dots
        writes(
            "exclusive = { device = \"A\", note = 1 } # mine\nplayback.shuffle = true\n",
            |home| set_dop(home, true).unwrap().dop && save_playback(home, Repeat::Queue, true).is_ok(),
            "exclusive = { device = \"A\", note = 1 , devices = { A = { dop = true } } } # mine\n\
             playback.shuffle = true\nplayback.repeat = \"queue\"\n",
        );
        // a file that is empty, or only a comment
        writes(
            "# nothing yet\n",
            |home| save_library_order(home, Order::Added).is_ok(),
            "# nothing yet\n[library]\nsort = \"added\"\n",
        );
        // a real name of a card needs quotes, in a new table and in one line
        let card = "hw:CARD=Audio,DEV=0";
        for (before, after) in [
            (
                "",
                "[exclusive]\ndevice = \"hw:CARD=Audio,DEV=0\"\n\n[exclusive.devices.\"hw:CARD=Audio,DEV=0\"]\ndop = true\n",
            ),
            (
                "exclusive = {}\n",
                "exclusive = { device = \"hw:CARD=Audio,DEV=0\" , devices = { \"hw:CARD=Audio,DEV=0\" = { dop = true } } }\n",
            ),
        ] {
            let both = |home: &Path| {
                choose_device(home, card).is_ok() && set_dop(home, true).is_ok() && remembered_dop(home, card)
            };
            writes(before, both, after);
        }
        // files of other hands: without the last end of line, with those of Windows, with a mark at the start
        for file in [
            "[library]\nsort = 'x' # one\n# two",
            "# one\r\n[a]\r\nb = 1 # two\r\n",
            "\u{feff}[a] # one\n# two\n",
        ] {
            let home = written(file);
            save_library_order(home.path(), Order::Added).unwrap();
            save_playback(home.path(), Repeat::Off, true).unwrap();
            assert_eq!(library_order(home.path()), Order::Added);
            assert!(Playback::read(home.path()).shuffle);
            let text = text(home.path());
            assert!(text.find("# one") < text.find("# two"), "{text:?}");
            assert!(text.find("# two") < text.find("[playback]"), "{text:?}");
        }
        // the earlier form's choice goes to its device with what is said of it
        writes(
            "[exclusive]\ndevice = \"A\"\n# it takes it\ndop = true # tried\nnote = 1\n",
            |home| choose_device(home, "B").is_ok_and(|now| !now.dop),
            "[exclusive]\ndevice = \"B\"\nnote = 1\n\n[exclusive.devices.A]\n# it takes it\ndop = true # tried\n",
        );
    }

    #[test]
    fn a_folder_that_goes_leaves_the_comments_of_the_list() {
        let list = "[library]\nfolders = [\n  # on the disk\n  \"/a\", # the old ones\n  \"/b\", # the new ones\n  \"/c\" # last\n]\n";
        for gone in ["/a", "/b", "/c"] {
            let home = written(list);
            remove_library_folder(home.path(), &[], Path::new(gone)).unwrap();
            let text = text(home.path());
            for comment in [
                "# on the disk\n",
                "# the old ones\n",
                "# the new ones\n",
                "# last\n",
            ] {
                assert!(text.contains(comment), "{gone}: {comment} in {text}");
            }
            assert_eq!(folders(&home).unwrap().len(), 2, "{text}");
            // and one that comes is written after them
            add_library_folder(home.path(), &[], Path::new("/d")).unwrap();
            let now = folders(&home).unwrap();
            assert_eq!((now.len(), now.last().unwrap().as_path()), (3, Path::new("/d")));
        }
    }

    #[test]
    fn a_link_in_the_place_of_the_file_stays_a_link() {
        let home = written("[library]\nsort = \"added\"\n");
        let kept = home.path().join("kept.toml");
        std::fs::rename(file(home.path()), &kept).unwrap();
        std::os::unix::fs::symlink(&kept, file(home.path())).unwrap();
        add_library_folder(home.path(), &[], Path::new("/media/a")).unwrap();
        assert!(file(home.path()).is_symlink());
        assert!(std::fs::read_to_string(&kept).unwrap().contains("/media/a"));
        assert_eq!(
            std::fs::read_dir(home.path()).unwrap().count(),
            2,
            "nothing is left beside it"
        );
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
            std::fs::read_dir(dir(home.path())).unwrap().count() == 1,
            "no temporary file is left"
        );

        // what the file holds that Onda does not know stays, at the top and in the section
        std::fs::write(
            file(home.path()),
            "volume_step = 3\n[exclusive]\ndevice = \"hw:CARD=One,DEV=0\"\nnote = \"mine\"\n[library]\nfolders = [\"a\", \"b\"]\n",
        )
        .unwrap();
        choose_device(home.path(), "hw:CARD=Two,DEV=0").unwrap();
        let after: DocumentMut = text(home.path()).parse().unwrap();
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
        let table: DocumentMut = text(home.path()).parse().unwrap();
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
