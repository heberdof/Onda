//! The words of a song, from the `.lrc` file of the same name beside it: read from the disk only, and
//! handed on as they are (the times too) to who shows them.

use std::{fs::File, io::Read, path::Path, sync::Arc};

use crate::{cue, track::Track};

/// The biggest file read as the words of a song.
const MAX: u64 = 256 * 1024;

/// The words beside `track`. `None` when there is no such file, or when it cannot be read or has nothing
/// to sing: none of that is a problem of the song.
///
/// A song of a cue sheet has them only when the file is that song alone: in a file with a whole disc the
/// times count from the start of the disc, not of the song.
pub fn beside(track: &Track) -> Option<Arc<str>> {
    if track.cue.is_some_and(|span| span.from != 0 || span.to.is_some()) {
        return None;
    }
    ["lrc", "LRC", "Lrc"]
        .iter()
        .find_map(|extension| read(&track.path.with_extension(extension)))
}

fn read(path: &Path) -> Option<Arc<str>> {
    // a pipe would hold the reader until somebody writes to it
    if !path.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX {
        return None;
    }
    let text = text_of(&bytes);
    (!text.contains('\0') && text.lines().any(has_words)).then(|| text.into())
}

/// UTF-16 when the file says so by its first two bytes, as some editors save it; else as a cue sheet is read.
fn text_of(bytes: &[u8]) -> String {
    let unit = match bytes {
        [0xFF, 0xFE, ..] => u16::from_le_bytes,
        [0xFE, 0xFF, ..] => u16::from_be_bytes,
        _ => return cue::text_of(bytes),
    };
    let units: Vec<u16> = bytes[2..].as_chunks().0.iter().map(|&pair| unit(pair)).collect();
    String::from_utf16_lossy(&units)
}

/// Whether a line has something after its tags (`[ar:...]`, `[00:01.00]`).
fn has_words(line: &str) -> bool {
    let mut rest = line.trim();
    while let Some((_, after)) = rest.strip_prefix('[').and_then(|tag| tag.split_once(']')) {
        rest = after.trim_start();
    }
    !rest.is_empty()
}
