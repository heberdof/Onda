//! Whether a file that does not play is one that only points to the internet: the text of a stream or of a list,
//! or a QuickTime film with nothing but an address. Only what is certain counts: an address that would be opened
//! (not one in a comment or the name of a vocabulary), of a machine that cannot be this one or one of the house.

use std::{io::Read, net::IpAddr, path::Path};

/// How much of the file is read: these files are small, and name their addresses early.
const START: u64 = 256 * 1024;
/// No address of a film is longer.
const LONGEST: usize = 2048;

/// `only_points`: GStreamer found that the file is only a list of addresses, or a film that names another file.
/// A song that does not play for another reason may have addresses too, in its comments, and is not one; an ASX
/// is, which GStreamer does not know, and which says what it is in its first word (as much of it as is read here
/// must be text; what comes after is not looked at).
pub fn points_to_the_internet(path: &Path, only_points: bool) -> bool {
    let mut start = Vec::new();
    let read = std::fs::File::open(path).and_then(|file| file.take(START).read_to_end(&mut start));
    let asx = || text_of(&start).is_some_and(|text| text.starts_with("<asx"));
    read.is_ok() && (only_points || asx()) && names_the_internet(&start)
}

fn names_the_internet(start: &[u8]) -> bool {
    if matches!(start.get(4..8), Some(b"moov" | b"ftyp")) {
        return film(start);
    }
    addresses(start).iter().any(|address| of_the_internet(address))
}

/// The text of a file that starts like this, in small letters; nothing for a file that is no text.
fn text_of(start: &[u8]) -> Option<String> {
    let text = match std::str::from_utf8(start) {
        Ok(text) => text,
        // the limit may have cut its last letter
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&start[..error.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    (!text.contains('\0')).then(|| text.to_ascii_lowercase())
}

/// The addresses that would be opened for a text that starts like this.
fn addresses(start: &[u8]) -> Vec<String> {
    let Some(text) = text_of(start) else {
        return Vec::new();
    };
    let text = text.as_str();
    if text.starts_with('<') {
        return markup(text);
    }
    // a line cut by the limit is not a whole address
    let whole = if start.len() as u64 == START {
        text.rsplit_once('\n').map_or("", |(whole, _)| whole)
    } else {
        text
    };
    let first = whole.lines().next().unwrap_or("").trim();
    if !first.starts_with("#extm3u") && !first.contains("://") {
        return Vec::new();
    }
    let mut found = Vec::new();
    for line in whole.lines().map(str::trim) {
        if !line.starts_with('#') {
            found.push(line.to_owned());
        } else if line.starts_with("#ext-x-") {
            found.extend(between(line, "uri=\"", '"'));
        }
    }
    found
}

/// What a DASH, a Smooth Streaming or an ASX text opens.
fn markup(text: &str) -> Vec<String> {
    let mut plain = String::new();
    let mut rest = text;
    while let Some((before, comment)) = rest.split_once("<!--") {
        plain += before;
        rest = comment.split_once("-->").map_or("", |(_, after)| after);
    }
    plain += rest;
    let plain = plain.replace(['\n', '\r', '\t'], " ").replace('\'', "\"");
    if plain.contains("<mpd") {
        let keys = [
            ("<baseurl>", '<'),
            (" media=\"", '"'),
            (" initialization=\"", '"'),
            (" sourceurl=\"", '"'),
        ];
        keys.iter()
            .flat_map(|(key, end)| between(&plain, key, *end))
            .collect()
    } else if plain.contains("<smoothstreamingmedia") {
        between(&plain, " url=\"", '"')
    } else if plain.starts_with("<asx") {
        between(&plain, "<ref href=\"", '"')
    } else {
        Vec::new()
    }
}

/// Each piece of `text` between `key` and the `end` that comes after it.
fn between(text: &str, key: &str, end: char) -> Vec<String> {
    let pieces = text.split(key).skip(1);
    pieces
        .filter_map(|piece| Some(piece.split_once(end)?.0.trim().to_owned()))
        .collect()
}

/// Whether a QuickTime film that has others in its place (`rmra`, with an `rdrf` for each) names one of the
/// internet. One address at a time, and none kept: the file says how many there are, and how long.
fn film(start: &[u8]) -> bool {
    let address = |at: usize| {
        // four bytes of flags, the kind, the length, the address
        let head = start.get(at + 8..at + 16)?;
        let size = usize::try_from(u32::from_be_bytes(head[4..].try_into().ok()?)).ok()?;
        let address = start.get(at + 16..)?.get(..size)?;
        (head[..4] == *b"url " && size <= LONGEST)
            .then(|| String::from_utf8_lossy(address).to_ascii_lowercase())
    };
    start.windows(4).any(|four| four == b"rmra")
        && (0..start.len())
            .filter(|at| start[*at..].starts_with(b"rdrf"))
            .filter_map(address)
            .any(|address| of_the_internet(address.trim_end_matches('\0')))
}

/// Whether the address is of the internet for certain: not of this computer, nor of the network of the house.
fn of_the_internet(address: &str) -> bool {
    const KINDS: [&str; 10] = [
        "http", "https", "icy", "rtsp", "rtsps", "rtmp", "rtmps", "mms", "mmsh", "ftp",
    ];
    // the endings kept for names that are not of the internet, and those that houses, firms and routers use
    const HOUSE: [&str; 14] = [
        "local",
        "localhost",
        "localdomain",
        "localdomain6",
        "lan",
        "home",
        "internal",
        "intranet",
        "corp",
        "private",
        "arpa",
        "test",
        "invalid",
        "box",
    ];
    let Some((kind, rest)) = address.split_once("://") else {
        return false;
    };
    if !KINDS.contains(&kind) || address.contains(char::is_whitespace) {
        return false;
    }
    let host = rest.split(['/', '?', '#', '\\']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or("");
    if let Some((inside, _)) = host.strip_prefix('[').and_then(|host| host.split_once(']')) {
        return inside.parse().is_ok_and(far);
    }
    let host = host.split(':').next().unwrap_or("").trim_end_matches('.');
    if let Ok(number) = host.parse() {
        return far(number);
    }
    // a name with a dot, whose last part is a word (`127.1` is a number too)
    host.rsplit_once('.').is_some_and(|(before, last)| {
        !before.is_empty() && last.starts_with(|c: char| c.is_alphabetic()) && !HOUSE.contains(&last)
    })
}

fn far(number: IpAddr) -> bool {
    match number.to_canonical() {
        IpAddr::V4(number) => {
            let [first, second, ..] = number.octets();
            // 100.64 to 100.127: inside the network of a provider
            let shared = first == 100 && (64..128).contains(&second);
            !(first == 0 || first >= 224 || shared)
                && !(number.is_private() || number.is_loopback() || number.is_link_local())
        }
        // what is given out to the internet
        IpAddr::V6(number) => number.segments()[0] & 0xe000 == 0x2000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_address_of_the_internet_for_certain_counts() {
        for far in [
            "http://radio.example.com/a.mp3",
            "https://pessoa@radio.example.com:8000",
            "rtsp://203.0.113.9/x",
            "http://[2001:db8::1]:80/x",
        ] {
            assert!(of_the_internet(far), "{far}");
        }
        for near in [
            "a.mp3",
            "/musicas/a.mp3",
            "file:///musicas/a.mp3",
            "file://servidor.example.com/a.mp3",
            "http://localhost/a",
            "http://127.0.0.1:80/a",
            "http://127.1/a",
            "http://192.168.0.10/a",
            "http://10.0.0.1/a",
            "http://100.64.0.1/a",
            "http://[::1]/a",
            "http://[::ffff:192.168.0.10]/a",
            "http://[fe80::1]/a",
            "http://nas/a",
            "http://nas.local/a",
            "http://casa.home.arpa./a",
            "http://nas.corp/a",
            "http://nas.private/a",
            "http://nas.test/a",
            "http://nas.invalid/a",
            "http://fritz.box/a",
            "http://nas.localdomain/a",
            "http://localhost6.localdomain6/a",
            "http:///a",
            "http://",
        ] {
            assert!(!of_the_internet(near), "{near}");
        }
    }

    #[test]
    fn what_would_not_be_opened_is_no_address() {
        for text in [
            r#"<MPD xmlns="urn:x" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><!-- <BaseURL>http://a.example.com/</BaseURL> --><BaseURL>som/</BaseURL></MPD>"#,
            r#"<asx version="3.0"><moreinfo href="http://a.example.com/"/><entry><ref href="a.wma"/></entry></asx>"#,
            "#EXTM3U\n# http://a.example.com/\n#EXTINF:3,uri=\"http://a.example.com/\"\na.mp3\n",
            "uma carta\nhttp://a.example.com/\n",
            "\0Loja: http://a.example.com/\nhttp://a.example.com/\n",
        ] {
            assert!(!names_the_internet(text.as_bytes()), "{text:?}");
        }
    }
}
