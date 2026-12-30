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
pub fn text_of(bytes: &[u8]) -> String {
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

/// The most lines shown of one song: with more, each line that passes would hold the window for longer than a frame.
const MAX_LINES: usize = 800;
/// The most letters shown of one line: a whole song written in one.
pub const MAX_LETTERS: usize = 2000;

/// A line of the words. One without text is a pause between the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// When it is sung, in nanoseconds from the start of the song; none has it in words without times.
    /// Below zero for one the file moves to before it.
    pub at: Option<i64>,
    pub text: String,
}

/// The lines of the words of a song. With times, one for each time, in their order; what has no time among them is
/// no line. Without any, the text as it is, but for the tags of the file (`[ar:...]`).
pub fn lines(text: &str) -> Vec<Line> {
    // the times of a line go with its place among the texts: one text may have thousands of them
    let (mut texts, mut timed, mut offset) = (Vec::new(), Vec::new(), 0);
    for raw in text.lines() {
        let mut rest = raw.trim();
        let before = timed.len();
        while let Some((tag, after)) = rest.strip_prefix('[').and_then(|tag| tag.split_once(']')) {
            if let Some(at) = time(tag) {
                timed.push((at, texts.len()));
            } else if let Some((name, value)) = tag.split_once(':').filter(|(name, _)| is_name(name)) {
                if name.trim().eq_ignore_ascii_case("offset") {
                    offset = value.trim().parse::<i32>().unwrap_or(0);
                }
            } else {
                break;
            }
            rest = after.trim_start();
        }
        // one with only tags is no line
        if !rest.is_empty() || raw.trim().is_empty() || timed.len() > before {
            texts.push(without_word_times(rest));
        }
    }
    let mut lines: Vec<Line> = if timed.is_empty() {
        let has_text = |text: &String| !text.is_empty();
        let first = texts.iter().position(has_text).unwrap_or(texts.len());
        let end = texts.iter().rposition(has_text).map_or(first, |last| last + 1);
        let lines = texts.drain(first..end).take(MAX_LINES + 1);
        lines.map(|text| Line { at: None, text }).collect()
    } else {
        // in the order of the file for those of one time
        timed.sort_by_key(|(at, _)| *at);
        let line = |&(at, text): &(i64, usize)| Line {
            // a positive one brings the words forward
            at: Some(at - i64::from(offset) * 1_000_000),
            text: texts[text].clone(),
        };
        timed.iter().take(MAX_LINES + 1).map(line).collect()
    };
    if lines.len() > MAX_LINES {
        // the last one shown tells that there is more, and is the one in evidence from its time on
        lines.truncate(MAX_LINES);
        lines[MAX_LINES - 1].text = "…".into();
    }
    lines
}

/// The first and the last of the lines sung at `place`: those of the last time that passed, for a line and its
/// translation have the same. None in a pause.
pub fn sung(lines: &[Line], place: i64) -> Option<(usize, usize)> {
    let last = lines
        .iter()
        .rposition(|line| line.at.is_some_and(|begins| begins <= place))?;
    let first = lines.iter().position(|line| line.at == lines[last].at)?;
    let words = lines[first..=last].iter().any(|line| !line.text.is_empty());
    words.then_some((first, last))
}

/// Whether `[name:...]` is a tag of the file, and not words: `[Refrão: Ana]` is sung.
fn is_name(name: &str) -> bool {
    [
        "ti", "ar", "al", "au", "lr", "by", "re", "ve", "tool", "length", "offset", "#",
    ]
    .iter()
    .any(|known| known.eq_ignore_ascii_case(name.trim()))
}

/// `mm:ss`, `mm:ss.xx` or `mm:ss:xx`, up to a day, in nanoseconds.
fn time(tag: &str) -> Option<i64> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let (minutes, seconds) = tag.split_once(':')?;
    let (seconds, part) = seconds.split_once(['.', ':']).unwrap_or((seconds, "0"));
    if ![minutes, seconds, part].into_iter().all(digits) {
        return None;
    }
    let whole = minutes.parse::<i64>().ok()?.checked_mul(60)?;
    let whole = whole.checked_add(seconds.parse().ok()?)?;
    let part: i64 = format!("{part:0<9.9}").parse().ok()?;
    (whole <= 24 * 3600).then_some(whole * 1_000_000_000 + part)
}

/// `text` without the `<mm:ss.xx>` some files put before each word: only the line is followed.
fn without_word_times(text: &str) -> String {
    let mut kept = String::new();
    for (at, piece) in text.split('<').enumerate() {
        match piece
            .split_once('>')
            .filter(|(tag, _)| at > 0 && time(tag).is_some())
        {
            // it stood between two spaces: one is enough
            Some((_, words)) if kept.is_empty() || kept.ends_with(' ') => kept.push_str(words.trim_start()),
            Some((_, words)) => kept.push_str(words),
            None => {
                kept.push_str(if at > 0 { "<" } else { "" });
                kept.push_str(piece);
            }
        }
    }
    let mut kept = kept.trim().replace(char::is_control, "");
    if let Some((end, _)) = kept.char_indices().nth(MAX_LETTERS) {
        kept.truncate(end);
        kept.push('…');
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = 1_000_000_000;

    fn timed(text: &str) -> Vec<(i64, String)> {
        let lines = lines(text).into_iter();
        lines
            .map(|line| (line.at.unwrap() / 1_000_000, line.text))
            .collect()
    }

    fn plain(text: &str) -> Vec<String> {
        let lines = lines(text).into_iter();
        lines
            .map(|line| {
                assert_eq!(line.at, None);
                line.text
            })
            .collect()
    }

    #[test]
    fn each_time_of_a_line_is_a_line_and_they_come_in_their_order() {
        let text = "[ar:Marina Calado]\n[00:12.50][01:00:25] Refrão \nsem tempo\n[00:01]Primeira\n[00:20.123]\n[9:99.x]nada\n";
        assert_eq!(
            timed(text),
            [
                (1_000, "Primeira".into()),
                (12_500, "Refrão".into()),
                (20_123, "".into()),
                (60_250, "Refrão".into())
            ]
        );
        assert_eq!(
            timed("[00:01.00]<00:01.00> Um <00:01.50> dois <3\n"),
            [(1_000, "Um dois <3".into())]
        );
        assert_eq!(timed("[1441:00]tarde demais\n[00:02]a\n"), [(2_000, "a".into())]);
        for absurd in [
            "307445734561825860:16",
            "153722867280912930:08",
            "9:99999999999999999999",
        ] {
            assert_eq!(timed(&format!("[{absurd}]x\n[00:02]a\n")), [(2_000, "a".into())]);
        }
    }

    #[test]
    fn the_offset_of_the_file_moves_the_words() {
        assert_eq!(
            timed("[offset:+500]\n[00:00.20]a\n[00:02.00]b\n"),
            [(-300, "a".into()), (1_500, "b".into())]
        );
        assert_eq!(timed("[00:02.00]b\n[offset:-500]\n"), [(2_500, "b".into())]);
        assert_eq!(timed("[OFFSET: 500]\n[00:02.00]b\n"), [(1_500, "b".into())]);
    }

    #[test]
    fn words_without_times_come_whole_and_the_tags_of_the_file_are_not_words() {
        let text = "[ti:Farol]\n\nUm\n[Refrão]\n\nDois [bis]\n\n";
        assert_eq!(plain(text), ["Um", "[Refrão]", "", "Dois [bis]"]);
        assert_eq!(plain("[ar:Marina]\n[Length: 3:20]\n"), [""; 0]);
        assert_eq!(plain("[Chorus: Ana]\nUm\n"), ["[Chorus: Ana]", "Um"]);
    }

    #[test]
    fn no_more_lines_than_can_be_shown() {
        assert_eq!(lines(&"a\n".repeat(5000)).len(), MAX_LINES);
        assert_eq!(lines(&"[00:01]a\n".repeat(5000)).len(), MAX_LINES);
        assert_eq!(lines(&"[00:01]".repeat(5000)).len(), MAX_LINES, "all in one line");
        let long = &plain(&"é".repeat(5000))[0];
        assert!(long.chars().count() == MAX_LETTERS + 1 && long.ends_with('…'));
    }

    #[test]
    fn the_last_line_shown_tells_that_there_is_more() {
        let count = MAX_LINES as i64;
        let line = |at: i64| format!("[{}:{:02}]v{at}\n", at / 60, at % 60);
        let whole = lines(&(0..count).map(line).collect::<String>());
        assert_eq!(whole.last().unwrap().text, "v799");
        let cut = lines(&(0..count + 100).map(line).collect::<String>());
        let last = Line {
            at: Some(799 * SECOND),
            text: "…".into(),
        };
        assert_eq!(
            (cut.len(), &cut[798].text[..], &cut[799]),
            (MAX_LINES, "v798", &last)
        );
        let sung = |second: i64| sung(&cut, second * SECOND);
        assert_eq!(
            [sung(798), sung(799), sung(9000)],
            [Some((798, 798)), Some((799, 799)), Some((799, 799))]
        );
        // and in words without times
        let many: String = (0..=count).map(|at| format!("v{at}\n")).collect();
        assert_eq!(plain(&many)[798..], ["v798", "…"]);
        assert_eq!(
            plain(&format!("\n\n{}\n\n", "a\n".repeat(MAX_LINES))),
            ["a"; MAX_LINES]
        );
    }

    #[test]
    fn the_translations_after_a_long_text_are_not_what_is_left_out() {
        let half = |what: &str| -> String {
            let line = |at: usize| format!("[{}:{:02}]{what}{at}\n", at / 60, at % 60);
            (0..600).map(line).collect()
        };
        let both = lines(&(half("v") + &half("t")));
        let text = |at: usize| &both[at].text[..];
        assert_eq!(
            [text(0), text(1), text(796), text(797), text(798), text(799)],
            ["v0", "t0", "v398", "t398", "v399", "…"]
        );
    }

    #[test]
    fn a_line_with_too_many_times_is_not_copied_for_each() {
        let most = || {
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            let line = status
                .lines()
                .find_map(|line| line.strip_prefix("VmHWM:"))
                .unwrap();
            line.trim().trim_end_matches(" kB").parse::<u64>().unwrap() / 1024
        };
        let hostile = "[00:01]".repeat(300_000) + &"a".repeat(MAX_LETTERS);
        let before = most();
        assert_eq!(lines(&hostile).len(), MAX_LINES);
        let megabytes = most() - before;
        assert!(megabytes < 200, "{megabytes}");
    }

    #[test]
    fn the_line_sung_is_the_last_that_began_and_none_in_a_pause() {
        let lines = lines("[00:01]a\n[00:02]b\n[00:03]\n[00:04]c\n");
        let at = |tenths: i64| sung(&lines, tenths * SECOND / 10);
        assert_eq!(
            [at(0), at(10), at(19), at(20)],
            [None, Some((0, 0)), Some((0, 0)), Some((1, 1))]
        );
        assert_eq!([at(35), at(40), at(9999)], [None, Some((3, 3)), Some((3, 3))]);
    }

    #[test]
    fn a_line_and_its_translation_are_sung_together() {
        let together = lines("[00:01]a\n[00:02]b\n[00:02]bê\n[00:03]c\n[00:03]\n[00:04]\n[00:04]\n");
        let at = |second: i64| sung(&together, second * SECOND);
        assert_eq!(
            [at(1), at(2), at(3), at(4)],
            [Some((0, 0)), Some((1, 2)), Some((3, 4)), None]
        );
        // those the file moves to before the song are not all of one time
        let early = lines("[offset:9000]\n[00:01]a\n[00:02]b\n");
        assert_eq!(sung(&early, 0), Some((1, 1)));
    }
}
