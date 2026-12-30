//! Cue sheets: the small text file that comes with a whole disc kept as one sound file, and says
//! where each song starts. Onda only reads it. Every song of the sheet becomes a track of the Fila
//! that plays its own stretch of the big file.
//!
//! What is read: `FILE`, `TRACK`, `TITLE`, `PERFORMER` and `INDEX`, in any case, with or without
//! quotes, with LF or CRLF line ends and a byte-order mark. What is skipped, without a word: `REM`,
//! `FLAGS`, `ISRC`, `CATALOG`, `SONGWRITER`, `PREGAP`, `POSTGAP`, `CDTEXTFILE`, every other command it
//! does not know, the indexes other than 00 and 01, and the tracks that are not audio (a song before one
//! ends where it starts).

use std::{
    io::Read,
    path::{Path, PathBuf},
};

use onda_exclusivo::{Span, UNITS_PER_SECOND};

use crate::{
    i18n::{fill, gettext},
    track::Track,
};

/// What is wrong with a sheet, in a way a person can be told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The sheet itself cannot be read.
    Unreadable(String),
    /// A line that cannot be understood (its number, from 1).
    Line(usize),
    /// The sound file the sheet names is not in the sheet's folder.
    MissingFile(String),
    /// The file the sheet names is in its folder and is not one of sound.
    NotSound(String),
    /// The file the sheet names is DSD, which Onda plays whole only.
    Dsd(String),
    /// The sheet has no song.
    NoSong,
    /// A song that does not say where it starts (its number).
    NoStart(u32),
    /// A song that starts where, or before, the one before it does (its number).
    OutOfOrder(u32),
}

impl Problem {
    /// One plain sentence saying what is wrong.
    pub fn sentence(&self) -> String {
        match self {
            Problem::Unreadable(why) => fill(gettext("a folha não pôde ser lida ({})"), &[why]),
            Problem::Line(at) => fill(gettext("a linha {} não se entende"), &[&at.to_string()]),
            Problem::MissingFile(name) => {
                fill(gettext("o arquivo de som {} não está na pasta da folha"), &[name])
            }
            Problem::NotSound(name) => fill(gettext("o arquivo {} não é um arquivo de som"), &[name]),
            Problem::Dsd(name) => fill(
                gettext(
                    "o arquivo {} é DSD, e o Onda não toca trechos de um arquivo DSD: abra o próprio arquivo para ouvi-lo inteiro",
                ),
                &[name],
            ),
            Problem::NoSong => gettext("a folha não tem nenhuma faixa"),
            Problem::NoStart(number) => {
                fill(gettext("a faixa {} não diz onde começa"), &[&number.to_string()])
            }
            Problem::OutOfOrder(number) => fill(
                gettext("a faixa {} não começa depois da anterior"),
                &[&number.to_string()],
            ),
        }
    }
}

/// One song as the sheet describes it, before the sound file is looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Song {
    /// Which `FILE` of the sheet it is in (from 0).
    pub file: usize,
    pub number: u32,
    pub title: String,
    pub artist: String,
    /// Where it starts and ends in its file, in 75ths of a second.
    pub span: Span,
}

/// What a sheet says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sheet {
    /// The name of the disc (the `TITLE` before the first song).
    pub album: String,
    pub files: Vec<String>,
    pub songs: Vec<Song>,
}

/// What Windows writes with the bytes 0x80 to 0x9F, which Latin-1 leaves without a letter (five are of nobody).
const WINDOWS: &str = "€\u{fffd}‚ƒ„…†‡ˆ‰Š‹Œ\u{fffd}Ž\u{fffd}\u{fffd}‘’“”•–—˜™š›œ\u{fffd}žŸ";

/// The text of the bytes: UTF-8 when they are, else Latin-1 with the letters Windows adds to it (what is no
/// letter shows as the replacement character). A byte-order mark is dropped.
pub fn text_of(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes
            .iter()
            .map(|&byte| match byte {
                0x80..=0x9F => WINDOWS.chars().nth(usize::from(byte - 0x80)).unwrap_or_default(),
                _ => char::from(byte),
            })
            .collect(),
    }
}

/// The value after a command: what is between the first and the last quote when it is quoted, else the
/// whole rest of the line.
fn value(rest: &str) -> String {
    let rest = rest.trim();
    match rest.strip_prefix('"') {
        Some(inside) => match inside.rfind('"') {
            Some(end) => inside[..end].to_owned(),
            None => inside.to_owned(),
        },
        None => rest.to_owned(),
    }
}

/// `FILE "name" WAVE`: the name, without the type that follows it.
fn file_name(rest: &str) -> Option<String> {
    let rest = rest.trim();
    let name = match rest.strip_prefix('"') {
        Some(inside) => inside[..inside.rfind('"')?].to_owned(),
        None => match rest.rsplit_once(char::is_whitespace) {
            Some((name, _type)) => name.trim().to_owned(),
            None => rest.to_owned(),
        },
    };
    (!name.is_empty()).then_some(name)
}

/// `mm:ss:ff` in 75ths of a second.
fn units_of(time: &str) -> Option<u64> {
    let mut parts = time.split(':');
    let (minutes, seconds, frames) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let number = |text: &str| -> Option<u64> {
        (!text.is_empty() && text.len() <= 9 && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    };
    let (minutes, seconds, frames) = (number(minutes)?, number(seconds)?, number(frames)?);
    (seconds < 60 && frames < UNITS_PER_SECOND)
        .then_some((minutes * 60 + seconds) * UNITS_PER_SECOND + frames)
}

/// The most tracks a sheet may have: a disc has no room for more.
const MAX_TRACKS: usize = 99;
/// The most sound files: one for each track, and one more for what comes before the first.
const MAX_FILES: usize = MAX_TRACKS + 1;
/// The most bytes a title, an artist or the name of a file may take: as long as a whole path can be,
/// and far longer than any title. The disc's own are copied to every song.
const MAX_WORDS: usize = 4096;

/// A sheet past one of the limits: it is no sheet of a disc.
fn too_big() -> Problem {
    Problem::Unreadable(gettext("é grande demais para ser uma folha"))
}

/// A song while its lines are being read.
struct Open {
    file: usize,
    number: u32,
    title: String,
    artist: String,
    index0: Option<u64>,
    index1: Option<u64>,
    /// Not an audio track: left out.
    audio: bool,
}

/// Reads the text of a sheet.
pub fn parse(text: &str) -> Result<Sheet, Problem> {
    let mut sheet = Sheet::default();
    let mut album_artist = String::new();
    let mut open: Option<Open> = None;
    let mut done: Vec<Open> = Vec::new();
    for (at, line) in text.lines().enumerate() {
        let line = line.trim().trim_start_matches('\u{feff}');
        let (command, rest) = match line.split_once(char::is_whitespace) {
            Some((command, rest)) => (command, rest),
            None => (line, ""),
        };
        let command = command.to_ascii_uppercase();
        if matches!(command.as_str(), "FILE" | "TITLE" | "PERFORMER") && rest.len() > MAX_WORDS {
            return Err(too_big());
        }
        match command.as_str() {
            "FILE" => {
                let name = file_name(rest).ok_or(Problem::Line(at + 1))?;
                // the same file named again goes on being the same file
                if sheet.files.last() != Some(&name) {
                    if sheet.files.len() == MAX_FILES {
                        return Err(too_big());
                    }
                    sheet.files.push(name);
                }
                // a song named with its gap in the file before (index 00 there, index 01 here) is this file's
                match open.as_mut().filter(|song| song.index1.is_none()) {
                    Some(song) => (song.file, song.index0) = (sheet.files.len() - 1, None),
                    None => done.extend(open.take()),
                }
            }
            "TRACK" => {
                done.extend(open.take());
                if done.len() == MAX_TRACKS {
                    return Err(too_big());
                }
                let mut words = rest.split_whitespace();
                let number = words
                    .next()
                    .and_then(|word| word.parse::<u32>().ok())
                    .ok_or(Problem::Line(at + 1))?;
                if sheet.files.is_empty() {
                    return Err(Problem::Line(at + 1));
                }
                open = Some(Open {
                    file: sheet.files.len() - 1,
                    number,
                    title: String::new(),
                    artist: String::new(),
                    index0: None,
                    index1: None,
                    audio: words.next().is_none_or(|kind| kind.eq_ignore_ascii_case("AUDIO")),
                });
            }
            "TITLE" => match open.as_mut() {
                Some(song) => song.title = value(rest),
                None => sheet.album = value(rest),
            },
            "PERFORMER" => match open.as_mut() {
                Some(song) => song.artist = value(rest),
                None => album_artist = value(rest),
            },
            "INDEX" => {
                let mut words = rest.split_whitespace();
                let number = words
                    .next()
                    .and_then(|word| word.parse::<u32>().ok())
                    .ok_or(Problem::Line(at + 1))?;
                let units = words.next().and_then(units_of).ok_or(Problem::Line(at + 1))?;
                let song = open.as_mut().ok_or(Problem::Line(at + 1))?;
                match number {
                    0 => song.index0 = Some(units),
                    1 => song.index1 = Some(units),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    done.extend(open.take());
    // a song ends where the next track of the same file starts; the last of a file ends with the file
    let mut out = Vec::new();
    for (at, song) in done.iter().enumerate().filter(|(_, song)| song.audio) {
        let mut from = song.index1.ok_or(Problem::NoStart(song.number))?;
        // with more than one file, what a file has before its first song belongs to no song of another
        // file: it is heard with that song. In one big file it is before the disc's first song: skipped
        if sheet.files.len() > 1 && (at == 0 || done[at - 1].file != song.file) {
            from = 0;
        }
        let to = match done.get(at + 1).filter(|next| next.file == song.file) {
            Some(next) => {
                // the stretch before a song (index 00) is the end of this one; before data it is data
                let to = next.index0.filter(|_| !next.audio).or(next.index1);
                let to = to.ok_or(Problem::NoStart(next.number))?;
                if to <= from {
                    return Err(Problem::OutOfOrder(next.number));
                }
                Some(to)
            }
            None => None,
        };
        out.push(Song {
            file: song.file,
            number: song.number,
            title: song.title.clone(),
            artist: if song.artist.is_empty() {
                album_artist.clone()
            } else {
                song.artist.clone()
            },
            span: Span { from, to },
        });
    }
    if out.is_empty() {
        return Err(Problem::NoSong);
    }
    sheet.songs = out;
    Ok(sheet)
}

/// The name of a sound file as the sheet writes it: only the last part is used, whatever system's
/// way of writing a path it is in (`/` or `\`). A part that is nothing, or a way up, names no file.
pub fn last_part(name: &str) -> Option<&str> {
    let part = name.rsplit(['/', '\\']).next()?;
    (!part.is_empty() && part != "." && part != "..").then_some(part)
}

/// The folder of a sheet: its list is read once at most, however many files the sheet names.
struct Folder<'a> {
    path: &'a Path,
    /// The names in it, in lower case and in order, with the file of each.
    list: std::cell::OnceCell<Vec<(String, PathBuf)>>,
}

impl Folder<'_> {
    fn list(&self) -> &[(String, PathBuf)] {
        self.list.get_or_init(|| {
            let mut list: Vec<(String, PathBuf)> = std::fs::read_dir(self.path)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| (entry.file_name().to_string_lossy().to_lowercase(), entry.path()))
                .collect();
            list.sort();
            list
        })
    }

    /// The sound file the sheet means by `name`: the one of that name, else the one that differs only in
    /// the case of the letters, else the one with the same name and another sound extension.
    fn find(&self, name: &str) -> Result<PathBuf, Problem> {
        let missing = || Problem::MissingFile(name.to_owned());
        let part = last_part(name).ok_or_else(missing)?;
        let lower = part.to_lowercase();
        let exact = self.path.join(part);
        let found = if exact.is_file() {
            Some(exact)
        } else {
            let mut same = self.list().iter().filter(|(have, _)| *have == lower);
            same.find(|(_, path)| path.is_file())
                .map(|(_, path)| path.clone())
        };
        match found {
            Some(path) if crate::scan::is_sound(&path) => Ok(path),
            found => self.same_name_other_sound(&lower).ok_or_else(|| match found {
                Some(path) if crate::scan::is_dsd(&path) => Problem::Dsd(name.to_owned()),
                Some(_) => Problem::NotSound(name.to_owned()),
                None => missing(),
            }),
        }
    }

    /// The sound file that has the name the sheet gives (in lower case), with another sound extension:
    /// only when there is exactly one (two would be a guess). A name with no extension has none.
    fn same_name_other_sound(&self, part: &str) -> Option<PathBuf> {
        let (stem, _) = part.rsplit_once('.')?;
        let mut found = self
            .list()
            .iter()
            .filter(|(have, path)| {
                have.rsplit_once('.')
                    .is_some_and(|(have, ext)| have == stem && crate::scan::SOUND.contains(&ext))
                    && path.is_file()
            })
            .map(|(_, path)| path.clone());
        let first = found.next()?;
        found.next().is_none().then_some(first)
    }
}

/// The most a sheet may hold, in bytes.
pub const MAX_SHEET: u64 = 1024 * 1024;

/// What opening a sheet gave: the tracks, and the sound files they play.
#[derive(Debug)]
pub struct Opened {
    pub tracks: Vec<Track>,
    pub files: Vec<PathBuf>,
    /// The songs as the sheet has them, one for each track.
    pub songs: Vec<Song>,
}

/// Reads the sheet at `path` and makes a track of each song. The sound files are looked for in the
/// folder of the sheet only.
pub fn open(path: &Path) -> Result<Opened, Problem> {
    // a pipe would wait for whoever writes to it, and a device has no end
    let unreadable = |error: std::io::Error| Problem::Unreadable(error.to_string());
    if !std::fs::metadata(path).map_err(unreadable)?.is_file() {
        return Err(Problem::Unreadable(gettext("não é um arquivo comum")));
    }
    // a sheet is a few kilobytes: what is bigger than this is no sheet, and is not read past the limit
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_SHEET + 1).read_to_end(&mut bytes))
        .map_err(unreadable)?;
    if bytes.len() as u64 > MAX_SHEET {
        return Err(too_big());
    }
    let sheet = parse(&text_of(&bytes))?;
    let folder = Folder {
        path: path.parent().unwrap_or(Path::new(".")),
        list: Default::default(),
    };
    let (mut tracks, mut files) = (Vec::new(), Vec::new());
    let mut last = None;
    for song in &sheet.songs {
        // only a file that has a song is looked for: one of a data track is not
        if last.replace(song.file) != Some(song.file) {
            files.push(folder.find(&sheet.files[song.file])?);
        }
        let mut track = Track::from_path(files.last().expect("the file of the song was just put there"));
        track.title = match song.title.is_empty() {
            true => fill(gettext("Faixa {}"), &[&song.number.to_string()]),
            false => song.title.clone(),
        };
        track.artist = song.artist.clone();
        track.album = sheet.album.clone();
        track.cue = Some(song.span);
        tracks.push(track);
    }
    Ok(Opened {
        tracks,
        files,
        songs: sheet.songs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = "REM GENRE Test\nPERFORMER \"Maria\"\nTITLE \"Disco de Teste\"\nFILE \"disco.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"Um\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Dois\"\n    PERFORMER \"Joana\"\n    INDEX 00 03:59:70\n    INDEX 01 04:00:10\n  TRACK 03 AUDIO\n    TITLE Três\n    INDEX 01 07:30:74\n";

    #[test]
    fn a_song_starts_at_its_index_one_and_ends_where_the_next_starts() {
        let sheet = parse(SHEET).unwrap();
        assert_eq!(sheet.album, "Disco de Teste");
        let spans: Vec<(u64, Option<u64>)> = sheet.songs.iter().map(|s| (s.span.from, s.span.to)).collect();
        assert_eq!(
            spans,
            [
                (0, Some(4 * 60 * 75 + 10)),
                (4 * 60 * 75 + 10, Some((7 * 60 + 30) * 75 + 74)),
                ((7 * 60 + 30) * 75 + 74, None),
            ],
            "the hidden stretch before a song stays at the end of the one before"
        );
        let titles: Vec<&str> = sheet.songs.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Um", "Dois", "Três"], "quoted and unquoted");
        let artists: Vec<&str> = sheet.songs.iter().map(|s| s.artist.as_str()).collect();
        assert_eq!(
            artists,
            ["Maria", "Joana", "Maria"],
            "the disc's artist stands for a song's"
        );
    }

    #[test]
    fn crlf_a_byte_order_mark_and_lower_case_are_read_the_same() {
        let plain = parse(SHEET).unwrap();
        let crlf = format!("\u{feff}{}", SHEET.replace('\n', "\r\n").to_lowercase());
        let other = parse(&crlf).unwrap();
        assert_eq!(plain.songs.len(), other.songs.len());
        assert_eq!(
            plain.songs.iter().map(|s| s.span).collect::<Vec<_>>(),
            other.songs.iter().map(|s| s.span).collect::<Vec<_>>()
        );
        assert_eq!(other.songs[0].title, "um");
    }

    #[test]
    fn what_is_not_understood_is_said_with_the_line() {
        for (text, problem) in [
            ("", Problem::NoSong),
            ("FILE \"a.flac\" WAVE\n", Problem::NoSong),
            ("TRACK 01 AUDIO\n", Problem::Line(1)),
            ("FILE \"a.flac\" WAVE\nTRACK uno AUDIO\n", Problem::Line(2)),
            (
                "FILE \"a.flac\" WAVE\nTRACK 01 AUDIO\nINDEX 01 xx\n",
                Problem::Line(3),
            ),
            (
                "FILE \"a.flac\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:61:00\n",
                Problem::Line(3),
            ),
            (
                "FILE \"a.flac\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:75\n",
                Problem::Line(3),
            ),
            (
                "FILE \"a.flac\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00\n",
                Problem::Line(3),
            ),
            (
                "FILE \"a.flac\" WAVE\nTRACK 01 AUDIO\nTITLE \"x\"\n",
                Problem::NoStart(1),
            ),
            (
                "FILE \"a.flac\" WAVE\nTRACK 01 AUDIO\nINDEX 01 01:00:00\nTRACK 02 AUDIO\nINDEX 01 00:30:00\n",
                Problem::OutOfOrder(2),
            ),
            ("FILE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n", Problem::Line(1)),
        ] {
            assert_eq!(parse(text).unwrap_err(), problem, "{text:?}");
        }
    }

    #[test]
    fn a_sheet_with_a_file_for_each_song_gives_each_its_own_file_and_data_tracks_are_left_out() {
        let sheet = parse(
            "FILE \"1.flac\" WAVE\nTRACK 01 AUDIO\nTITLE \"A\"\nINDEX 01 00:02:00\nFILE \"2.flac\" WAVE\nTRACK 02 AUDIO\nTITLE \"B\"\nINDEX 01 00:00:00\nTRACK 03 MODE1/2352\nINDEX 01 03:00:00\n",
        )
        .unwrap();
        assert_eq!(sheet.files, ["1.flac", "2.flac"]);
        assert_eq!(sheet.songs.len(), 2, "the data track is not a song");
        assert_eq!(
            sheet.songs[0].span,
            Span { from: 0, to: None },
            "what its file has before it is heard with it"
        );
        assert_eq!(sheet.songs[1].file, 1);
        assert_eq!(
            sheet.songs[1].span,
            Span {
                from: 0,
                to: Some(3 * 60 * 75)
            },
            "it ends where the data track starts"
        );
        // the stretch before a data track is already data
        let sheet = parse(
            "FILE a WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 MODE1/2352\nINDEX 00 02:58:00\nINDEX 01 03:00:00\nTRACK 03 AUDIO\nINDEX 01 05:00:00\n",
        )
        .unwrap();
        let spans: Vec<_> = sheet.songs.iter().map(|s| (s.span.from, s.span.to)).collect();
        assert_eq!(spans, [(0, Some(178 * 75)), (300 * 75, None)]);
        assert_eq!(
            parse("FILE a WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 MODE1/2352\n"),
            Err(Problem::NoStart(2)),
            "where the song ends is not known"
        );
    }

    #[test]
    fn what_a_file_has_before_its_first_song_is_that_songs_only_with_more_than_one_file() {
        let spans = |text: &str| -> Vec<(u64, Option<u64>)> {
            let songs = parse(text).unwrap().songs;
            songs.iter().map(|s| (s.span.from, s.span.to)).collect()
        };
        let songs = "TRACK 01 AUDIO\nINDEX 00 00:00:00\nINDEX 01 00:02:00\nTRACK 02 AUDIO\nINDEX 00 00:08:00\nINDEX 01 00:10:00\n";
        assert_eq!(
            spans(&format!("FILE a WAVE\n{songs}")),
            [(150, Some(750)), (750, None)],
            "one big file: it is skipped"
        );
        assert_eq!(
            spans(&format!("FILE a WAVE\n{songs}FILE b WAVE\n{songs}")),
            [(0, Some(750)), (750, None), (0, Some(750)), (750, None)],
            "the first song of each file, and only it"
        );
        assert_eq!(
            spans(&format!(
                "FILE a WAVE\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\n{}FILE b WAVE\n{songs}",
                "TRACK 02 AUDIO\nINDEX 01 00:09:00\n"
            ))[0],
            (675, None),
            "a data track before it is not sound"
        );
        assert_eq!(
            spans(
                "FILE a WAVE\nTRACK 01 AUDIO\nINDEX 01 00:02:00\nFILE a WAVE\nTRACK 02 AUDIO\nINDEX 01 00:10:00\n"
            ),
            [(150, Some(750)), (750, None)],
            "the same file named again is still one big file"
        );
    }

    #[test]
    fn a_song_named_in_the_file_before_with_its_gap_plays_the_file_its_index_one_is_in() {
        let sheet = parse(
            "FILE \"1.wav\" WAVE\nTRACK 01 AUDIO\nTITLE \"A\"\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nTITLE \"B\"\nINDEX 00 03:20:00\nFILE \"2.wav\" WAVE\nINDEX 01 00:00:00\n",
        )
        .map_err(|problem| problem.sentence())
        .unwrap();
        let songs: Vec<_> = sheet
            .songs
            .iter()
            .map(|s| (s.title.as_str(), s.file, s.span.from, s.span.to))
            .collect();
        assert_eq!(songs, [("A", 0, 0, None), ("B", 1, 0, None)]);
        // a song that never says where it starts is still told, whatever file comes after it
        assert_eq!(
            parse("FILE a WAVE\nTRACK 01 AUDIO\nFILE b WAVE\nTRACK 02 AUDIO\nINDEX 01 00:00:00\n"),
            Err(Problem::NoStart(1))
        );
    }

    #[test]
    fn unquoted_names_with_spaces_and_quotes_inside_a_title() {
        let sheet =
            parse("FILE my disc.flac WAVE\nTRACK 01 AUDIO\nTITLE \"The \"Best\" of\"\nINDEX 01 00:00:00\n")
                .unwrap();
        assert_eq!(sheet.files, ["my disc.flac"]);
        assert_eq!(sheet.songs[0].title, "The \"Best\" of");
    }

    #[test]
    fn text_is_utf8_first_then_latin_1_and_what_cannot_be_read_is_the_replacement_character() {
        assert_eq!(text_of("Águas".as_bytes()), "Águas");
        assert_eq!(text_of(b"\xC1guas"), "Águas", "Latin-1");
        assert_eq!(text_of(b"a\x81b"), "a\u{fffd}b");
        assert_eq!(text_of(b"\xEF\xBB\xBFabc"), "abc");
    }

    #[test]
    fn only_the_last_part_of_a_path_names_the_file() {
        assert_eq!(last_part("C:\\Music\\Disc\\a.flac"), Some("a.flac"));
        assert_eq!(last_part("/etc/passwd"), Some("passwd"));
        assert_eq!(last_part("../../a.flac"), Some("a.flac"));
        assert_eq!(last_part("a.flac"), Some("a.flac"));
        assert_eq!(last_part(".."), None);
        assert_eq!(last_part("dir/"), None);
        assert_eq!(last_part(""), None);
    }

    #[test]
    fn the_folder_is_listed_once_however_many_files_are_looked_for() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.wav"), b"a").unwrap();
        let folder = Folder {
            path: dir.path(),
            list: Default::default(),
        };
        assert_eq!(folder.find("A.WAV"), Ok(dir.path().join("a.wav")));
        // a file that comes after the list was read is not in it
        std::fs::write(dir.path().join("b.wav"), b"b").unwrap();
        assert_eq!(folder.find("B.WAV"), Err(Problem::MissingFile("B.WAV".into())));
        assert_eq!(
            folder.find("b.wav"),
            Ok(dir.path().join("b.wav")),
            "by its own name"
        );
    }

    /// Whatever the bytes are, reading them never panics: a table of hostile inputs and a run of
    /// pseudo-random ones (the lock holds no test-generation crate).
    #[test]
    fn no_bytes_make_it_panic() {
        let mut inputs: Vec<Vec<u8>> = vec![
            vec![],
            vec![0xFF; 64],
            b"\"".to_vec(),
            b"FILE \"".to_vec(),
            b"FILE \"\" \nTRACK\nINDEX\n".to_vec(),
            b"TRACK 99999999999999999999 AUDIO".to_vec(),
            b"FILE a\nTRACK 1\nINDEX 1 99999999999:99:99\n".to_vec(),
            b"FILE a\nTRACK 1\nINDEX 1 18446744073:00:00\n".to_vec(),
            b"\xEF\xBB\xBF\xEF\xBB\xBFFILE".to_vec(),
            "FILE \"é\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n\u{0}\n"
                .as_bytes()
                .to_vec(),
            b"\r\r\r\n\n\r".to_vec(),
        ];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let words: [&[u8]; 14] = [
            b"FILE",
            b"TRACK",
            b"INDEX",
            b"TITLE",
            b"PERFORMER",
            b"\"",
            b" ",
            b"\n",
            b"01",
            b":",
            b"00:00:00",
            b"AUDIO",
            b"\r\n",
            b"\xFF",
        ];
        for _ in 0..3000 {
            let mut bytes = Vec::new();
            for _ in 0..40 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                bytes.extend_from_slice(words[(seed % words.len() as u64) as usize]);
            }
            inputs.push(bytes);
        }
        for bytes in inputs {
            let _ = parse(&text_of(&bytes));
        }
    }
}
