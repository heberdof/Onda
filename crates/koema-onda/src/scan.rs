//! What a file or folder given to Onda turns into: the files that can be sound or video, in a stable order,
//! and what was left out and why. Onda only reads; it never writes to the person's files or folders.

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

/// Extensions of the sound files Onda tries (the formats of the request, and the common ones
/// GStreamer decodes beside them).
pub const SOUND: &[&str] = &[
    "flac", "wav", "wave", "mp3", "ogg", "oga", "opus", "m4a", "mp4a", "aac", "alac", "aif", "aiff", "wv",
    "ape", "wma", "mka", "mpc", "tta", "caf", "weba",
];

/// DSD, which the exclusive mode reads by its own reader. Apart from `SOUND` because a cue sheet cannot
/// play a stretch of one.
pub const DSD: &[&str] = &["dsf", "dff"];

/// The cue sheet: the text that tells where the songs of a disc kept in one file start.
pub const CUE: &str = "cue";

/// Lists of songs: a text with a file on each line.
pub const LIST: &[&str] = &["m3u", "m3u8"];

/// Video files: they enter the Fila as music does, and the probe tells whether there is a picture in them.
pub const VIDEO: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "avi", "mov", "mpg", "mpeg", "ogv", "wmv", "ts",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// Not a sound file (a picture, a text, a cue sheet).
    NotSound,
    /// The file or folder cannot be read.
    Unreadable(String),
    /// It does not exist.
    Missing,
    /// A cue sheet that cannot be opened: what is wrong with it, as a sentence.
    Sheet(String),
    /// Named by a list of songs with an address that is not a place on this computer.
    Elsewhere,
    /// A list of songs that was not read to its end: it, and the lists before it, go past the limit. Whether
    /// it was the limit of songs.
    ListCut(bool),
    /// A list that names no song, or is no text.
    EmptyList,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Scan {
    pub files: Vec<PathBuf>,
    pub left_out: Vec<(PathBuf, Why)>,
    /// The places in `files` of what was found inside a folder (the others were named by the person): the
    /// same file may be there both ways.
    pub in_folders: HashSet<usize>,
    /// What in a folder could not be looked at: it is not known to be missing, nor what it is.
    pub unseen: Vec<PathBuf>,
}

/// Whether the name says the file may be sound or video, or a cue sheet.
pub fn is_known(path: &Path) -> bool {
    let ext = extension(path);
    ext == CUE
        || [SOUND, DSD, VIDEO]
            .iter()
            .any(|kind| kind.contains(&ext.as_str()))
}

/// Whether the name says the file is a cue sheet.
pub fn is_cue(path: &Path) -> bool {
    extension(path) == CUE
}

/// Whether the name says the file is a list of songs.
pub fn is_list(path: &Path) -> bool {
    LIST.contains(&extension(path).as_str())
}

/// Whether the name says the file is one of sound.
pub fn is_sound(path: &Path) -> bool {
    SOUND.contains(&extension(path).as_str())
}

/// Whether the name says the file is one of DSD.
pub fn is_dsd(path: &Path) -> bool {
    DSD.contains(&extension(path).as_str())
}

/// Whether the name says the file is a video (the probe has the last word, once it has read it).
pub fn is_video(path: &Path) -> bool {
    let ext = extension(path);
    VIDEO.contains(&ext.as_str()) && !SOUND.contains(&ext.as_str())
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn sort_key(path: &Path) -> (String, PathBuf) {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    (name, path.to_owned())
}

/// The files in `paths`, a folder read recursively (its entries by name, without regard to case,
/// folders and files together), the paths given in the order given.
///
/// A file named by the person is always tried, even with an extension Onda does not know:
/// GStreamer says if it plays. Inside a folder only the known sound and video extensions are taken,
/// and the rest is counted as left out.
pub fn scan(paths: &[PathBuf]) -> Scan {
    let mut found = Scan::default();
    let mut seen = HashSet::new();
    for path in paths {
        match fs::metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                found.left_out.push((path.clone(), Why::Missing))
            }
            Err(error) => found
                .left_out
                .push((path.clone(), Why::Unreadable(error.to_string()))),
            Ok(meta) if meta.is_dir() => walk(path, &mut found, &mut seen),
            // (a sheet that is no file is told by who reads sheets, which does not open it)
            Ok(meta) if meta.is_file() || is_cue(path) => found.files.push(path.clone()),
            // a pipe or a device: whoever opens it may wait for good
            Ok(_) => found.left_out.push((path.clone(), Why::NotSound)),
        }
    }
    found
}

/// The paths in a folder, in a stable order, without the hidden ones, and what went wrong with an entry that could
/// not be read, if one could not.
pub fn list(dir: &Path) -> io::Result<(Vec<PathBuf>, Option<io::Error>)> {
    let (mut paths, mut unread) = (Vec::new(), None);
    for entry in fs::read_dir(dir)? {
        match entry {
            Ok(entry) if entry.file_name().as_encoded_bytes().starts_with(b".") => {}
            Ok(entry) => paths.push(entry.path()),
            Err(error) => unread = Some(error),
        }
    }
    paths.sort_by_key(|path| sort_key(path));
    Ok((paths, unread))
}

/// What a path found in a folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    /// It may be sound or video, or a cue sheet, by its name.
    File,
    Other,
}

/// Looks at a path found in a folder. An error says that it was not seen, not that nothing is there.
pub fn kind(path: &Path) -> io::Result<(Kind, fs::Metadata)> {
    let meta = fs::metadata(path)?;
    let kind = if meta.is_dir() {
        Kind::Folder
    } else if is_known(path) && (meta.is_file() || is_cue(path)) {
        Kind::File
    } else {
        Kind::Other
    };
    Ok((kind, meta))
}

/// The answer about `path`, or nothing if it is not there any more, not even as a link to nowhere: that is seen.
pub fn if_there<T>(path: &Path, answer: io::Result<T>) -> io::Result<Option<T>> {
    let gone = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
    match answer {
        Err(error) if gone(&error) && path.symlink_metadata().is_err_and(|error| gone(&error)) => Ok(None),
        answer => answer.map(Some),
    }
}

fn walk(dir: &Path, found: &mut Scan, seen: &mut HashSet<PathBuf>) {
    // a link back up the tree is read once
    let Ok(real) = fs::canonicalize(dir) else {
        found.left_out.push((dir.to_owned(), Why::Missing));
        return;
    };
    if !seen.insert(real) {
        return;
    }
    let (entries, unread) = match list(dir) {
        Ok(listed) => listed,
        Err(error) => {
            found
                .left_out
                .push((dir.to_owned(), Why::Unreadable(error.to_string())));
            return;
        }
    };
    if unread.is_some() {
        found.unseen.push(dir.to_owned());
    }
    for entry in entries {
        match kind(&entry) {
            Ok((Kind::Folder, _)) => walk(&entry, found, seen),
            Ok((Kind::File, _)) => {
                found.in_folders.insert(found.files.len());
                found.files.push(entry);
            }
            Ok((Kind::Other, _)) => found.left_out.push((entry, Why::NotSound)),
            Err(_) => found.unseen.push(entry),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    #[test]
    fn what_could_not_be_looked_at_is_told_apart_from_what_was_left_out() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("a.mp3"));
        let gone = dir.path().join("gone.mp3");
        std::os::unix::fs::symlink(dir.path().join("nowhere"), &gone).unwrap();
        let found = scan(&[dir.path().to_owned()]);
        assert_eq!(found.files, [dir.path().join("a.mp3")]);
        assert_eq!(found.unseen, [gone]);
        assert!(found.left_out.is_empty());
    }

    #[test]
    fn a_folder_is_read_whole_in_a_stable_order_and_what_is_not_sound_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for name in [
            "B/02.flac",
            "B/01.mp3",
            "a/x.ogg",
            "a/cover.jpg",
            "c.opus",
            "clip.mkv",
            ".hidden/z.flac",
        ] {
            touch(&root.join(name));
        }
        let first = scan(&[root.to_owned()]);
        let names: Vec<_> = first
            .files
            .iter()
            .map(|file| file.strip_prefix(root).unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a/x.ogg", "B/01.mp3", "B/02.flac", "c.opus", "clip.mkv"]);
        assert_eq!(first.left_out.len(), 1);
        assert!(
            first
                .left_out
                .contains(&(root.join("a/cover.jpg"), Why::NotSound))
        );
        assert_eq!(scan(&[root.to_owned()]), first, "the same order every time");
    }

    #[test]
    fn what_is_not_there_is_said_and_a_file_given_by_name_is_tried() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("song.weird"));
        let found = scan(&[dir.path().join("song.weird"), dir.path().join("nothing.flac")]);
        assert_eq!(found.files, [dir.path().join("song.weird")]);
        assert_eq!(found.left_out, [(dir.path().join("nothing.flac"), Why::Missing)]);
    }

    #[test]
    fn a_folder_that_links_back_up_is_read_once() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("a/one.flac"));
        std::os::unix::fs::symlink(dir.path(), dir.path().join("a/loop")).unwrap();
        assert_eq!(scan(&[dir.path().to_owned()]).files.len(), 1);
    }
}
