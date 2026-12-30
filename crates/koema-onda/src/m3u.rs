//! Lists of songs (`.m3u` and `.m3u8`): a text with a file on each line, whole, from the folder of the list,
//! or as a `file://` address. Onda only reads them: the files a list names are opened in its place, in its
//! order. The lines that start with `#` (comments, and what `#EXTINF` says of a song, which its own file
//! says better) name nothing.

use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    vec::IntoIter,
};

use crate::{
    cue::{self, text_of},
    lyrics,
    scan::{self, Why},
};

/// The most songs, lines and bytes taken from lists in one opening, counting the lists that the lists name. A line
/// may be no song (a file that is missing, an address, another list): there is room for as many of those.
// shortcut: as many rows as the Fila makes without the window being felt to stop; more when its rows are recycled
pub const MAX_NAMED: usize = 2_000;
pub const MAX_LINES: usize = 2 * MAX_NAMED;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

type LeftOut = Vec<(PathBuf, Why)>;

enum Named {
    File(PathBuf),
    /// An address that is no file of this computer.
    Elsewhere(PathBuf),
}

/// `given` with the files of each list in the place of the list, and what of the lists is left out. A list named
/// by another is read in its place, once, and so is a cue sheet. The last sheet may have more songs than there is
/// room for: it comes with how many of them go in.
pub fn expand(given: &[PathBuf]) -> (Vec<PathBuf>, LeftOut, Option<(PathBuf, usize)>) {
    let (mut paths, mut left_out, mut cut_sheet) = (Vec::new(), Vec::new(), None);
    let mut room = Room {
        lines: MAX_LINES,
        bytes: MAX_BYTES,
    };
    let mut songs = MAX_NAMED;
    let mut sheets = HashSet::new();
    for path in given {
        if !scan::is_list(path) || !path.is_file() {
            paths.push(path.clone());
            continue;
        }
        let mut seen = HashSet::new();
        // the lists being read, each named by the one before it
        let mut cut = false;
        let mut open = vec![read(path, &mut room, &mut seen, &mut left_out, &mut cut)];
        while let Some(list) = open.last_mut() {
            let Some(named) = list.next() else {
                open.pop();
                continue;
            };
            match named {
                Named::Elsewhere(address) => left_out.push((address, Why::Elsewhere)),
                // a folder, or a pipe that would wait for whoever writes to it
                Named::File(file) if file.exists() && !file.is_file() => left_out.push((file, Why::NotSound)),
                Named::File(file) if scan::is_list(&file) && file.is_file() => {
                    open.push(read(&file, &mut room, &mut seen, &mut left_out, &mut cut));
                }
                Named::File(file) => {
                    // what is not there is told, and is no song
                    let mut adds = usize::from(file.exists());
                    if scan::is_cue(&file) {
                        if !sheets.insert(real(&file)) {
                            continue;
                        }
                        // a sheet that is none adds no song, and is read all the same
                        let size =
                            fs::metadata(&file).map_or(0, |meta| meta.len().min(cue::MAX_SHEET) as usize);
                        if size > room.bytes {
                            cut = true;
                            break;
                        }
                        room.bytes -= size;
                        // opened again when its songs go to the Fila: here only to count them
                        adds = cue::open(&file).map_or(0, |sheet| sheet.tracks.len());
                    }
                    if adds > songs {
                        if songs > 0 {
                            cut_sheet = Some((file.clone(), songs));
                            paths.push(file);
                        }
                        songs = 0;
                        cut = true;
                        break;
                    }
                    songs -= adds;
                    paths.push(file);
                }
            }
        }
        if cut {
            left_out.push((path.clone(), Why::ListCut(songs == 0)));
        }
    }
    (paths, left_out, cut_sheet)
}

/// The same file by every name it has.
pub fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// What may still be kept in this opening.
struct Room {
    lines: usize,
    bytes: usize,
}

/// What the list at `path` names, up to the room there is (`cut` says that it names more); nothing when it was
/// read before.
fn read(
    path: &Path,
    room: &mut Room,
    seen: &mut HashSet<PathBuf>,
    left_out: &mut LeftOut,
    cut: &mut bool,
) -> IntoIter<Named> {
    if !seen.insert(real(path)) {
        return Vec::new().into_iter();
    }
    let mut leave = |why| left_out.push((path.to_owned(), why));
    let mut text = Vec::new();
    let done: io::Result<usize> =
        fs::File::open(path).and_then(|file| file.take(room.bytes as u64 + 1).read_to_end(&mut text));
    if let Err(error) = done {
        leave(Why::Unreadable(error.to_string()));
        return Vec::new().into_iter();
    }
    let too_big = text.len() > room.bytes;
    // all that was read counts, also what is thrown away below
    let left = room.bytes.saturating_sub(text.len());
    if too_big {
        // up to the last whole line
        text.truncate(room.bytes);
        text.truncate(text.iter().rposition(|&byte| byte == b'\n').unwrap_or(0));
    }
    room.bytes = left;
    let mut named = Vec::new();
    let text = lines_of(&text);
    // no text has a zero in it
    if !text.contains('\0') {
        let folder = path.parent().unwrap_or(Path::new(""));
        named.extend(
            text.lines()
                .filter_map(|line| name(line, folder))
                .take(room.lines + 1),
        );
    }
    let more = named.len() > room.lines;
    named.truncate(room.lines);
    room.lines -= named.len();
    if too_big || more {
        *cut = true;
    } else if named.is_empty() {
        leave(Why::EmptyList);
    }
    named.into_iter()
}

/// The text of a list: a name written in another way than the rest does not spoil the rest.
fn lines_of(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return lyrics::text_of(bytes);
    }
    let mut text = String::new();
    for line in bytes.split(|&byte| byte == b'\n') {
        text += &text_of(line);
        text.push('\n');
    }
    text
}

/// What a line of a list in `folder` names, if anything.
fn name(line: &str, folder: &Path) -> Option<Named> {
    let line = line.trim_end();
    if line.is_empty() || line.trim_start().starts_with('#') {
        return None;
    }
    let is_file = line
        .get(..6)
        .is_some_and(|start| start.eq_ignore_ascii_case("file:/"));
    Some(if is_file {
        match glib::filename_from_uri(line) {
            Ok((path, host)) if host.as_ref().is_none_or(|host| is_here(host)) => Named::File(path),
            Ok((path, _)) => Named::Elsewhere(path),
            // no file has such an address: it is told as one that does not exist
            Err(_) => Named::File(folder.join(line)),
        }
    } else if is_address(line) {
        Named::Elsewhere(line.into())
    } else {
        let file = folder.join(line);
        // Windows writes the folders with the other bar, which here may be part of a name
        let turned = || folder.join(line.replace('\\', "/"));
        Named::File(if line.contains('\\') && !file.exists() && turned().exists() {
            turned()
        } else {
            file
        })
    })
}

/// Whether `host` is this computer.
fn is_here(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.eq_ignore_ascii_case(&glib::host_name())
}

/// Whether the line starts as an address does: a scheme, then `://`.
fn is_address(line: &str) -> bool {
    line.split_once("://").is_some_and(|(scheme, _)| {
        scheme.starts_with(|first: char| first.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    })
}
