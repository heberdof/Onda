//! Whether a file stops before the end it says it has: an interrupted copy, half a download. Only a `.wav` and a `.flac`
//! say it for certain, so only they are looked at, and in doubt nothing is said: a whole song is never called incomplete.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

/// How much of its sound, in nanoseconds, is in a file that was cut. None for one that was not, or that does not tell.
pub fn left(path: &Path) -> Option<u64> {
    let mut file = File::open(path).ok()?;
    let long = file.metadata().ok()?.len();
    match &take::<4>(&mut file, 0)? {
        b"RIFF" => wav(&mut file, long),
        b"fLaC" => flac(&mut file, long),
        _ => None,
    }
}

fn take<const N: usize>(file: &mut File, at: u64) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

fn nanos(units: u64, in_a_second: u64) -> Option<u64> {
    let nanos = u128::from(units) * 1_000_000_000;
    u64::try_from(nanos.checked_div(in_a_second.into())?).ok()
}

/// From this size on, the length that a `.wav` says is not believed: a program that writes to a pipe does not know it yet
/// and puts the greatest there is, near 2 GiB or near 4 GiB.
// shortcut: a `.wav` of more than 2 GiB that was cut is not told; only one that says its length in another way could be
const UNKNOWN: u64 = 0x7F00_0000;

/// A file has far fewer pieces than this before its sound. One whose room was made before it came is full of zeros,
/// which look like pieces with nothing in them, without end.
const PIECES: usize = 1000;

fn wav(file: &mut File, long: u64) -> Option<u64> {
    let mut in_a_second = 0;
    let mut at = 12;
    for _ in 0..PIECES {
        let head = take::<8>(file, at)?;
        let size = u64::from(u32::from_le_bytes(head[4..].try_into().ok()?));
        at += 8;
        match &head[..4] {
            b"fmt " => in_a_second = u32::from_le_bytes(take::<12>(file, at)?[8..].try_into().ok()?).into(),
            b"data" => {
                let has = long.saturating_sub(at);
                // some programs count the header too: less than a tenth of a second is no cut
                let cut = size < UNKNOWN && size > has + in_a_second / 10;
                return if cut { nanos(has, in_a_second) } else { None };
            }
            _ => {}
        }
        at += size + size % 2;
    }
    None
}

/// No more than this is read of the end of a `.flac`.
const TAIL: u64 = 4 << 20;

/// The start and the end of a frame of a `.flac`, in samples.
type Frame = (u64, u64);

fn flac(file: &mut File, long: u64) -> Option<u64> {
    let info = take::<18>(file, 8)?;
    let number = |from: usize, to: usize| {
        info[from..to]
            .iter()
            .fold(0, |all, &byte| all << 8 | u64::from(byte))
    };
    // the greatest frame in samples, which in most files is every one but the last, and the greatest in bytes
    let (block, largest) = (number(2, 4), number(7, 10));
    let (rate, total) = (number(10, 13) >> 4, number(13, 18) & 0xF_FFFF_FFFF);
    // a stream does not know how long it will be
    if total == 0 {
        return None;
    }
    let mut sound = 4;
    let mut pieces = 0;
    loop {
        let head = take::<4>(file, sound)?;
        sound += 4 + u64::from(u32::from_be_bytes([0, head[1], head[2], head[3]]));
        pieces += 1;
        if head[0] & 0x80 != 0 {
            break;
        }
        if pieces == PIECES {
            return None;
        }
    }
    // the last frames are there, whatever a program put after them
    let read = if largest == 0 {
        TAIL
    } else {
        (largest * 3 + (64 << 10)).min(TAIL)
    };
    let from = long.saturating_sub(read).max(sound);
    let mut tail = Vec::new();
    file.seek(SeekFrom::Start(from)).ok()?;
    file.take(read).read_to_end(&mut tail).ok()?;
    let frames: Vec<Frame> = (0..tail.len())
        .filter_map(|at| frame(&tail[at..], block))
        .collect();
    // what looks like the start of a frame may be sound: only two in a row are believed, and a frame that ends where the
    // file says it does is enough for it to be whole
    let last = frames
        .windows(2)
        .filter(|two| two[0].1 == two[1].0)
        .map(|two| two[1].1)
        .max()?;
    let whole = frames.iter().any(|&(_, end)| end + rate / 10 >= total);
    if whole { None } else { nanos(last, rate) }
}

/// The frame whose header `bytes` start with. In a file with frames of one size, `block`, the header has its number.
fn frame(bytes: &[u8], block: u64) -> Option<Frame> {
    let &[0xFF, second @ (0xF8 | 0xF9), sizes, kind, first, ..] = bytes else {
        return None;
    };
    // kinds that there are not
    if sizes >> 4 == 0 || sizes & 0xF == 0xF || kind >> 4 > 10 || kind & 1 != 0 {
        return None;
    }
    // written as a letter of UTF-8 is, and longer
    let more = match first.leading_ones() {
        0 => 0,
        ones @ 2..=7 => ones as usize - 1,
        _ => return None,
    };
    let mut at = 5 + more;
    let mut number = u64::from(first) & (0x7F >> if more == 0 { 0 } else { more + 1 });
    for &byte in bytes.get(5..at)? {
        if byte >> 6 != 0b10 {
            return None;
        }
        number = number << 6 | u64::from(byte & 0x3F);
    }
    let long = match sizes >> 4 {
        1 => 192,
        code @ 2..=5 => 576 << (code - 2),
        code @ (6 | 7) => {
            let said = bytes.get(at..at + usize::from(code) - 5)?;
            at += said.len();
            said.iter().fold(0, |all, &byte| all << 8 | u64::from(byte)) + 1
        }
        code => 256 << (code - 8),
    };
    at += match sizes & 0xF {
        12 => 1,
        13 | 14 => 2,
        _ => 0,
    };
    if *bytes.get(at)? != crc8(&bytes[..at]) {
        return None;
    }
    let start = if second & 1 == 1 { number } else { number * block };
    Some((start, start + long))
}

fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |crc, byte| {
        (0..8).fold(
            crc ^ byte,
            |crc, _| if crc & 0x80 != 0 { crc << 1 ^ 7 } else { crc << 1 },
        )
    })
}
