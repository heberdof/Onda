//! Covers: the one a file carries or one that lies in its folder, kept as a copy in Onda's own cache
//! folder so a program on the bus (a desktop's media widget) can be handed a `file://` address of a file that stays.
//! The person's files and folders are only read.

use std::{
    fs, io,
    io::Read,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Once,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, SystemTime},
};

use gtk4::{gdk_pixbuf::Pixbuf, gio};

use crate::{probe, shelf};

/// Where the copies are: `koema-onda/covers` in the user's cache folder.
pub fn cache_dir() -> PathBuf {
    glib::user_cache_dir().join("koema-onda").join("covers")
}

/// The extension of a picture by its media type, `None` for what is not a picture Onda keeps.
pub fn extension_of(media_type: &str) -> Option<&'static str> {
    match media_type {
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        _ => None,
    }
}

/// The extension of a picture by its first bytes.
pub fn extension_of_bytes(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0xFF, 0xD8, 0xFF, ..] => Some("jpg"),
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [b'G', b'I', b'F', ..] => Some("gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        _ => None,
    }
}

/// The width and the height that a picture says it has, by its first bytes: nothing is opened for it.
fn size_of(bytes: &[u8]) -> Option<(u32, u32)> {
    let pair = |at: usize| Some([*bytes.get(at)?, *bytes.get(at + 1)?]);
    let big = |at: usize| pair(at).map(|two| u32::from(u16::from_be_bytes(two)));
    let little = |at: usize| pair(at).map(|two| u32::from(u16::from_le_bytes(two)));
    let whole = |at: usize| Some(little(at)? | (little(at + 2)? << 16));
    match extension_of_bytes(bytes)? {
        "png" => {
            let whole = |at: usize| Some((big(at)? << 16) | big(at + 2)?);
            Some((whole(16)?, whole(20)?))
        }
        "gif" => {
            // the size at the beginning is of the screen, and a picture in it may be bigger than that
            let (mut width, mut height) = (little(6)?, little(8)?);
            let colours = |about: u8| if about & 0x80 == 0 { 0 } else { 6 << (about & 7) };
            let mut at = 13 + colours(*bytes.get(10)?);
            loop {
                match bytes.get(at) {
                    Some(0x2C) => {
                        (width, height) = (width.max(little(at + 5)?), height.max(little(at + 7)?));
                        at += 11 + colours(*bytes.get(at + 9)?);
                    }
                    Some(0x21) => at += 2,
                    Some(0x3B) | None => return Some((width, height)),
                    // some go on after it and some do not: what is there is not known
                    Some(_) => return None,
                }
                // what is in it, in pieces that each say how long they are, up to an empty one
                while let Some(&long) = bytes.get(at).filter(|&&long| long > 0) {
                    at += 1 + usize::from(long);
                }
                at += 1;
            }
        }
        "webp" => {
            // as in a GIF, what is shown may have a size and the picture in it a bigger one
            let (mut width, mut height) = (0, 0);
            let mut at = 12;
            while let (Some(name), Some(long)) = (bytes.get(at..at + 4), whole(at + 4)) {
                let part = at + 8;
                let size = match name {
                    // the two high bits are not of the size
                    b"VP8 " => (little(part + 6)? & 0x3FFF, little(part + 8)? & 0x3FFF),
                    b"VP8L" => {
                        let both = whole(part + 1)?;
                        ((both & 0x3FFF) + 1, ((both >> 14) & 0x3FFF) + 1)
                    }
                    b"VP8X" => {
                        let side = |at: usize| Some(little(at)? + (u32::from(*bytes.get(at + 2)?) << 16) + 1);
                        (side(part + 4)?, side(part + 7)?)
                    }
                    // one of many pictures: it is in parts too, after where it is and how long it is shown
                    b"ANMF" => {
                        at = part + 16;
                        continue;
                    }
                    _ => (0, 0),
                };
                (width, height) = (width.max(size.0), height.max(size.1));
                at = part + (long as usize).next_multiple_of(2);
            }
            (width > 0).then_some((width, height))
        }
        _ => {
            // the parts of a JPEG, one after the other, up to the one that says the size
            let mut at = 2;
            loop {
                while *bytes.get(at)? != 0xFF || matches!(*bytes.get(at + 1)?, 0 | 0xFF) {
                    at += 1;
                }
                match bytes[at + 1] {
                    0xC4 | 0xC8 | 0xCC => {}
                    0xC0..=0xCF => return Some((big(at + 7)?, big(at + 5)?)),
                    // these have nothing in them
                    0x01 | 0xD0..=0xD9 => {
                        at += 2;
                        continue;
                    }
                    _ => {}
                }
                at += 2 + big(at + 2)? as usize;
            }
        }
    }
}

/// The biggest file of a picture that is a cover. One that was scanned to be printed has some 20 MB, and more than one is
/// read at the same time.
const BIGGEST_FILE: u64 = 32 << 20;

/// The most bytes that a cover takes when it is opened, until it is made small: 8000 × 8000 points of 4 bytes. A file of a
/// few KB can say that it has thousands of times as many.
const MOST_OPENED: u64 = 256_000_000;

/// How many bytes a point of the picture takes when it is opened: 4, but in a PNG 6 with 16 bits for each colour, and 8 if
/// it has transparency too, which it may say in a part of its own before the data. Where there may be many pictures, each
/// is put over the one before it: measured with up to 30 of them, that takes some twice as much in a GIF and in a WebP,
/// and three times in a PNG, however many they are.
fn bytes_of_a_point(bytes: &[u8]) -> u64 {
    match extension_of_bytes(bytes) {
        Some("png") => {}
        Some("gif") => return 8,
        Some("webp")
            if bytes[12..].starts_with(b"VP8X") && bytes.get(20).is_some_and(|about| about & 2 != 0) =>
        {
            return 8;
        }
        _ => return 4,
    }
    let (mut clear, mut many) = (false, false);
    let mut at = 8;
    while let (Some(long), Some(name)) = (bytes.get(at..at + 4), bytes.get(at + 4..at + 8)) {
        match name {
            b"tRNS" => clear = true,
            b"acTL" => many = true,
            b"IDAT" => break,
            _ => {}
        }
        // how long it is, its name and its sum are not counted in it
        at += 12 + long.iter().fold(0, |all, &byte| all << 8 | usize::from(byte));
    }
    match (bytes.get(24), bytes.get(25)) {
        _ if many => 12,
        (Some(16), Some(6)) => 8,
        (Some(16), Some(2)) if clear => 8,
        (Some(16), Some(2)) => 6,
        _ => 4,
    }
}

/// Whether Onda has a picture opened: it is asked before, for whoever opens it, here or in another process, opens it whole.
fn is_a_cover(bytes: &[u8]) -> bool {
    bytes.len() as u64 <= BIGGEST_FILE
        && size_of(bytes).is_some_and(|(width, height)| {
            u64::from(width) * u64::from(height) <= MOST_OPENED / bytes_of_a_point(bytes)
        })
}

/// The picture in the file `path`, as far as it may be one: of a file that is too big, only enough to know that it is.
fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(BIGGEST_FILE + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The picture that lies in `dir` as a cover: `cover`, `folder`, `front` or `albumart`, in a kind of
/// picture the screen shows, whatever the case of the name.
pub fn in_folder(dir: &Path) -> Option<PathBuf> {
    const NAMES: [&str; 4] = ["cover", "folder", "front", "albumart"];
    let mut best: Option<(usize, PathBuf)> = None;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let name = path.file_stem()?.to_string_lossy().to_lowercase();
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let Some(rank) = NAMES.iter().position(|known| *known == name) else {
            continue;
        };
        if !["jpg", "jpeg", "png", "webp"].contains(&ext.as_str()) || !path.is_file() {
            continue;
        }
        if best.as_ref().is_none_or(|(at, kept)| (rank, &path) < (*at, kept)) {
            best = Some((rank, path));
        }
    }
    best.map(|(_, path)| path)
}

/// The biggest side of the small copy of a cover, in pixels: twice the place it has in a row of the Fila.
const SMALL: i32 = 80;

/// Where the small copy of the cover `kept` is, if it could be made.
pub fn small(kept: &Path) -> PathBuf {
    kept.with_extension("small.png")
}

/// Makes `folder` for the person alone: the covers tell what they listen to.
fn made_folder(folder: &Path) -> io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)
}

/// Closes to the others the folder of the covers an earlier Onda left open. Where it cannot be, Onda goes on.
/// A link in its place is followed: whoever moved the covers by one keeps that place, and it is closed there.
pub fn close_folder(cache: &Path) {
    if cache.is_dir() {
        let _ = fs::set_permissions(cache, fs::Permissions::from_mode(0o700));
    }
}

/// Has `write` make a file, which is `path` once it is whole: a reader never sees half a picture. Each time under a name
/// of its own, for the same one may be made twice at the same time.
fn written_whole(path: &Path, write: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    static MADE: AtomicU64 = AtomicU64::new(0);
    let made = MADE.fetch_add(1, Relaxed);
    let part = path.with_extension(format!("{}-{made}.part", std::process::id()));
    // on the disk before it has its name: a power cut would leave an empty file with it, which would be taken for good
    let done = fs::File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&part)
        .and_then(|_| write(&part))
        .and_then(|()| fs::File::open(&part)?.sync_all())
        .and_then(|()| fs::rename(&part, path));
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    done
}

fn save(picture: &Pixbuf, path: &Path, kind: &str, options: &[(&str, &str)]) -> io::Result<()> {
    written_whole(path, |part| {
        picture.savev(part, kind, options).map_err(io::Error::other)
    })
}

/// How long a file that was not written whole stays: it is written in moments, but maybe by another Onda.
const HALF_STAYS: Duration = Duration::from_secs(3600);

/// Removes from `folder` what an Onda that ended in the middle left half written.
fn remove_halves(folder: &Path) {
    for file in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = file.path();
        let written = file.metadata().and_then(|about| about.modified()).ok();
        if path.extension().is_some_and(|ext| ext == "part")
            && written.is_some_and(|at| at.elapsed().is_ok_and(|ago| ago > HALF_STAYS))
        {
            let _ = fs::remove_file(path);
        }
    }
}

/// Keeps `bytes` as a file in `cache` (named by what is in it, so one cover is kept once), with a small copy
/// beside it, and gives its path. Not one that is too big: the pages and the desktop open the copy that is kept.
pub fn keep(cache: &Path, bytes: &[u8], extension: &str) -> io::Result<PathBuf> {
    if !is_a_cover(bytes) {
        return Err(io::Error::other(
            "too big for a cover, or it does not say its size",
        ));
    }
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    bytes.hash(&mut hasher);
    let path = cache.join(format!("{:016x}-{}.{extension}", hasher.finish(), bytes.len()));
    if !path.is_file() {
        made_folder(cache)?;
        static ONCE: Once = Once::new();
        ONCE.call_once(|| remove_halves(cache));
        written_whole(&path, |part| fs::write(part, bytes))?;
    }
    let small = small(&path);
    if !small.is_file()
        && let Ok(picture) = Pixbuf::from_file_at_scale(&path, SMALL, SMALL, true)
    {
        // without it the cover itself is drawn
        let _ = save(&picture, &small, "png", &[]);
    }
    Ok(path)
}

/// A copy in `cache` of the cover file `source`.
pub fn keep_file(cache: &Path, source: &Path) -> io::Result<PathBuf> {
    let bytes = read(source)?;
    let ext = extension_of_bytes(&bytes).ok_or_else(|| io::Error::other("not a picture Onda keeps"))?;
    keep(cache, &bytes, ext)
}

/// The biggest side of the copy of a cover that a card shows, in pixels: twice its place on the screen.
const CARD: i32 = 320;

/// How much of the disk the copies for the cards may take: those of some two thousand albums.
const CARDS_ROOM: u64 = 64 << 20;

/// The picture in `bytes`, as big as a card shows it.
fn picture(bytes: Vec<u8>) -> Option<Pixbuf> {
    if !is_a_cover(&bytes) {
        return None;
    }
    let bytes = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
    Pixbuf::from_stream_at_scale(&bytes, CARD, CARD, true, None::<&gio::Cancellable>).ok()
}

/// The copy, for a card, of the cover of the song in the file `sound`: the one it carries, the one in its folder or, when
/// that is the folder of a disc, the one in the folder above. It is made in `cache` the first time; that there is none is
/// kept too, for the file is not to be read each time. It reads the disk: not for the thread of the window.
pub fn for_card(cache: &Path, sound: &Path) -> Option<PathBuf> {
    card_within(cache, sound, CARDS_ROOM)
}

fn card_within(cache: &Path, sound: &Path, room: u64) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let folder = sound.parent()?;
    let file = fs::metadata(sound).ok()?;
    // a file that changed, or a folder that something came to, is looked at again
    let mut hasher = std::hash::DefaultHasher::new();
    (sound, file.len(), file.modified().ok()).hash(&mut hasher);
    let above = folder.parent().filter(|_| shelf::disc_of(folder).is_some());
    let folders = || std::iter::once(folder).chain(above);
    for folder in folders() {
        fs::metadata(folder).ok()?.modified().ok().hash(&mut hasher);
    }
    let cards = cache.join("cards");
    let card = cards.join(format!("{:016x}.card", hasher.finish()));
    if let Ok(kept) = fs::File::options().append(true).open(&card) {
        // the ones not shown for the longest go first
        let _ = kept.set_modified(SystemTime::now());
        return kept.metadata().is_ok_and(|kept| kept.len() > 0).then_some(card);
    }
    let carried = probe::probe(sound).ok().and_then(|info| info.cover);
    let cover = carried
        .and_then(|(bytes, _)| picture(bytes))
        .or_else(|| folders().find_map(|folder| picture(read(&in_folder(folder)?).ok()?)));
    made_folder(&cards).ok()?;
    match &cover {
        Some(cover) if cover.has_alpha() => save(cover, &card, "png", &[]),
        Some(cover) => save(cover, &card, "jpeg", &[("quality", "88")]),
        None => written_whole(&card, |part| fs::write(part, [])),
    }
    .ok()?;
    make_room(&cards, room);
    cover.map(|_| card)
}

/// Removes the oldest files of `folder` when they take more than `room` together, so that they take three quarters.
fn make_room(folder: &Path, room: u64) {
    let Ok(files) = fs::read_dir(folder) else { return };
    let mut files: Vec<_> = files
        .flatten()
        .filter_map(|file| {
            let about = file.metadata().ok()?;
            Some((about.modified().ok()?, about.len(), file.path()))
        })
        .collect();
    let mut taken: u64 = files.iter().map(|(_, size, _)| size).sum();
    if taken <= room {
        return;
    }
    files.sort();
    for (_, size, path) in files {
        if taken <= room / 4 * 3 {
            return;
        }
        if fs::remove_file(path).is_ok() {
            taken -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What says that it is one, and its size.
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0DIHDR\0\0\0\x01\0\0\0\x01";

    #[test]
    fn a_cover_in_the_folder_is_found_by_name_and_copied_once() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Folder.PNG"), PNG).unwrap();
        fs::write(dir.path().join("notes.png"), PNG).unwrap();
        let found = in_folder(dir.path()).unwrap();
        assert_eq!(found, dir.path().join("Folder.PNG"));
        let cache = dir.path().join("cache");
        let one = keep_file(&cache, &found).unwrap();
        let two = keep_file(&cache, &found).unwrap();
        assert_eq!(one, two);
        assert_eq!(fs::read(&one).unwrap(), PNG);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
    }

    #[test]
    fn what_is_not_a_picture_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("cover.jpg"), b"text").unwrap();
        assert!(keep_file(dir.path(), &dir.path().join("cover.jpg")).is_err());
        assert!(in_folder(&dir.path().join("none")).is_none());
    }

    fn draw(path: &Path, (width, height): (i32, i32)) {
        let picture = Pixbuf::new(gtk4::gdk_pixbuf::Colorspace::Rgb, false, 8, width, height).unwrap();
        picture.fill(0xE0_20_30_FF);
        picture.savev(path, "png", &[]).unwrap();
    }

    #[test]
    fn a_cover_wanted_by_many_at_once_comes_to_all_of_them() {
        gstreamer::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cover = dir.path().join("cover.png");
        draw(&cover, (600, 600));
        for lap in 0..20 {
            let sound = dir.path().join(format!("{lap}.flac"));
            fs::write(&sound, "no sound").unwrap();
            let kept = dir.path().join(format!("kept {lap}"));
            let begin = std::sync::Barrier::new(6);
            let (cards, copies): (Vec<_>, Vec<_>) = std::thread::scope(|scope| {
                let one = || {
                    begin.wait();
                    let card = card_within(&dir.path().join("cache"), &sound, CARDS_ROOM);
                    begin.wait();
                    (card, keep_file(&kept, &cover))
                };
                let all: Vec<_> = (0..6).map(|_| scope.spawn(one)).collect();
                all.into_iter().map(|one| one.join().unwrap()).unzip()
            });
            assert!(cards.iter().all(|card| card.is_some()), "lap {lap}: {cards:?}");
            assert!(copies.iter().all(|copy| copy.is_ok()), "lap {lap}: {copies:?}");
        }
        let left = fs::read_dir(dir.path().join("cache/cards")).unwrap();
        let names: Vec<_> = left.map(|file| file.unwrap().path()).collect();
        assert_eq!(names.len(), 20, "nothing half made stays: {names:?}");
    }

    #[test]
    fn a_picture_that_is_too_big_is_not_opened() {
        gstreamer::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let cover = dir.path().join("cover.png");
        let sound = dir.path().join("1.flac");
        // each time another file: what was found for one is kept
        let opened = |bytes: &[u8]| {
            fs::write(&cover, bytes).unwrap();
            fs::write(&sound, bytes.len().to_string()).unwrap();
            let _ = fs::remove_dir_all(&cache);
            // the card, and the copy for the Fila and the other pages, as a file of the folder and as one that a song has
            let ext = extension_of_bytes(bytes).unwrap();
            let kept = [
                keep_file(&cache, &cover).is_ok(),
                keep(&cache, bytes, ext).is_ok(),
            ];
            (for_card(&cache, &sound).is_some(), kept)
        };
        let (yes, no) = ((true, [true; 2]), (false, [false; 2]));
        // 35 bytes that say they are 5656 × 5656 points, and one more on each side
        assert_eq!(opened(&gif(5656, 5656)), yes);
        assert_eq!(opened(&gif(5657, 5657)), no);
        // and one that says it is small, with a picture inside that is not: the first, and one after it
        assert_eq!(opened(&gif_with((10, 10), &[(9000, 9000)])), no);
        assert_eq!(opened(&gif_with((10, 10), &[(1, 1), (9000, 9000)])), no);
        assert_eq!(opened(&gif_with((10, 10), &[(1, 1), (10, 10)])), yes);

        // the same with a kind of picture that has the size of its screen at the beginning too
        assert_eq!(
            opened(&webp(&[
                (b"VP8X", &screen(10, 10)),
                (b"VP8 ", &lossy(9000, 9000))
            ])),
            no
        );

        // the whole of a file that is as big as may be, and none of one that is bigger
        let mut bytes = gif(900, 600);
        bytes.resize(BIGGEST_FILE as usize, 0);
        assert_eq!(opened(&bytes), yes);
        bytes.push(0);
        assert_eq!(opened(&bytes), no);
    }

    #[test]
    fn a_picture_that_takes_more_for_each_point_may_have_fewer() {
        // the depth and the kind of colour that a PNG says it has
        let png_with = |side: u32, depth: u8, kind: u8, parts: &[u8]| {
            let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
            bytes.extend([side.to_be_bytes(), side.to_be_bytes()].concat());
            bytes.extend([depth, kind, 0, 0, 0]);
            // the sum of the part
            bytes.extend([0; 4]);
            bytes.extend(parts);
            is_a_cover(&bytes)
        };
        let png = |side, depth, kind| png_with(side, depth, kind, &[]);
        for (most, depth, kind) in [
            (8000, 1, 0),
            (8000, 8, 0),
            (8000, 8, 2),
            (8000, 8, 3),
            (8000, 8, 6),
            (8000, 16, 0),
            (8000, 16, 4),
            (6531, 16, 2),
            (5656, 16, 6),
        ] {
            assert!(png(most, depth, kind), "{most}, {depth} bits of kind {kind}");
            assert!(
                !png(most + 1, depth, kind),
                "{}, {depth} bits of kind {kind}",
                most + 1
            );
        }
        assert!(!png(u32::MAX, 16, 6));
        // with a colour that is not seen, it is opened with transparency; but not for what is in the data of the picture
        let clear = b"\0\0\0\x06tRNS\0\0\0\0\0\0\0\0\0\0\0\0\0\0IDAT";
        assert!(png_with(5656, 16, 2, clear) && !png_with(5657, 16, 2, clear));
        assert!(png_with(6531, 16, 2, b"\0\0\0\x04IDATtRNS"));
        assert!(png_with(8000, 8, 2, clear));
        // what a text says is not a part of the file, and a part that goes past the end is the last one
        let text = |said: &[u8]| [b"\0\0\0\x04tEXt", said, &[0; 4]].concat();
        assert!(!png_with(5657, 16, 2, &[&text(b"IDAT")[..], clear].concat()));
        assert!(png_with(6531, 16, 2, &text(b"tRNS")));
        assert!(png_with(
            6531,
            16,
            2,
            &[b"\xFF\xFF\xFF\xFFtEXt", &clear[..]].concat()
        ));
        // one of many pictures, which it says before the data too
        let many = b"\0\0\0\x08acTL\0\0\0\x03\0\0\0\0\0\0\0\0\0\0\0\0IDAT";
        for kind in [2, 6] {
            assert!(png_with(4618, 8, kind, many) && !png_with(4619, 8, kind, many));
        }
        // and what comes after the data changes nothing
        let after = |part: &[u8]| [&b"\0\0\0\0IDAT\0\0\0\0"[..], part].concat();
        assert!(png_with(6531, 16, 2, &after(clear)) && png_with(8000, 8, 6, &after(many)));
        // a GIF and a WebP of many pictures put each over the one before it too
        assert!(is_a_cover(&gif(5656, 5656)) && !is_a_cover(&gif(5657, 5657)));
        let shown = |side: u32, many: u8| {
            let mut about = screen(side, side);
            about[0] = many;
            is_a_cover(&webp(&[(b"VP8X", &about)]))
        };
        assert!(shown(5656, 2) && !shown(5657, 2) && shown(8000, 0));
    }

    /// A WebP with these parts, each after its name and how long it is.
    fn webp(parts: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut bytes = b"RIFF\0\0\0\0WEBP".to_vec();
        for (name, part) in parts {
            bytes.extend([&name[..], &(part.len() as u32).to_le_bytes(), part].concat());
            // each begins at an even place
            bytes.resize(bytes.len().next_multiple_of(2), 0);
        }
        bytes
    }

    /// The beginning of the part of a WebP that says the size of what is shown.
    fn screen(width: u32, height: u32) -> Vec<u8> {
        let side = |side: u32| (side - 1).to_le_bytes()[..3].to_vec();
        [vec![0; 4], side(width), side(height)].concat()
    }

    /// The beginning of the picture of a WebP.
    fn lossy(width: u16, height: u16) -> Vec<u8> {
        // the two high bits of each are not of the size
        let side = |side: u16| (side | 0x4000).to_le_bytes();
        [&[0, 0, 0, 0x9D, 1, 0x2A][..], &side(width), &side(height)].concat()
    }

    /// A picture with one point in a corner of a screen of this size.
    fn gif(width: u16, height: u16) -> Vec<u8> {
        gif_with((width, height), &[(1, 1)])
    }

    /// The same with pictures of these sizes, each after a part that is not a picture. The points that it does not have
    /// are left out.
    fn gif_with(screen: (u16, u16), pictures: &[(u16, u16)]) -> Vec<u8> {
        let mut bytes = b"GIF89a".to_vec();
        let size = |(width, height): (u16, u16)| [width.to_le_bytes(), height.to_le_bytes()].concat();
        bytes.extend(size(screen));
        bytes.extend([0x80, 0, 0, 200, 30, 40, 0, 0, 0]);
        for &picture in pictures {
            // how long it is shown
            bytes.extend([0x21, 0xF9, 4, 0, 5, 0, 0, 0]);
            bytes.extend([0x2C, 0, 0, 0, 0]);
            bytes.extend(size(picture));
            // with colours of its own
            bytes.extend([0x80, 9, 9, 9, 0, 0, 0]);
            bytes.extend([2, 2, 0x44, 1, 0]);
        }
        bytes.push(0x3B);
        bytes
    }

    #[test]
    fn a_picture_says_its_size_before_it_is_opened() {
        let dir = tempfile::tempdir().unwrap();
        let drawn = Pixbuf::new(gtk4::gdk_pixbuf::Colorspace::Rgb, false, 8, 901, 602).unwrap();
        for kind in ["png", "jpeg"] {
            let path = dir.path().join(kind);
            drawn.savev(&path, kind, &[]).unwrap();
            assert_eq!(size_of(&fs::read(path).unwrap()), Some((901, 602)), "{kind}");
        }
        assert_eq!(size_of(&gif(901, 602)), Some((901, 602)));
        assert_eq!(
            size_of(&gif_with((3, 700), &[(901, 2), (5, 602)])),
            Some((901, 700))
        );
        // a progressive one, with a small picture inside its data and more than one byte between two parts
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1, 0, 9, 0xFF, 0xC0, 0, 17, 8, 0, 1];
        jpeg.extend([
            0xFF, 0xFF, 0xC4, 0, 3, 0, 0xFF, 0xC2, 0, 17, 8, 0x40, 1, 0x30, 2, 3,
        ]);
        assert_eq!(size_of(&jpeg), Some((0x3002, 0x4001)));
        assert_eq!(size_of(&webp(&[(b"VP8 ", &lossy(901, 602))])), Some((901, 602)));
        // 14 bits of each, less one
        let both = 900u32 | (601 << 14);
        let lossless = [&[0x2F][..], &both.to_le_bytes()].concat();
        assert_eq!(size_of(&webp(&[(b"VP8L", &lossless)])), Some((901, 602)));
        let screen = |width, height| screen(width, height);
        let of = |parts: &[(&[u8; 4], &[u8])]| size_of(&webp(parts));
        assert_eq!(of(&[(b"VP8X", &screen(66_437, 602))]), Some((66_437, 602)));
        // the picture inside is bigger than what is shown, after a part of an odd length
        let parts: [(&[u8; 4], &[u8]); 3] = [
            (b"VP8X", &screen(3, 700)),
            (b"ICCP", &[1, 2, 3]),
            (b"VP8L", &lossless),
        ];
        assert_eq!(of(&parts), Some((901, 700)));
        // and with more than one, each inside a part of its own, with where it is and how long it is shown
        let shown = |inside: Vec<u8>| [vec![0; 16], inside[12..].to_vec()].concat();
        let (one, two) = (
            shown(webp(&[(b"VP8 ", &lossy(1, 1))])),
            shown(webp(&[(b"ALPH", &[7]), (b"VP8 ", &lossy(901, 602))])),
        );
        let parts: [(&[u8; 4], &[u8]); 4] = [
            (b"VP8X", &screen(3, 3)),
            (b"ANIM", &[0; 6]),
            (b"ANMF", &one),
            (b"ANMF", &two),
        ];
        assert_eq!(of(&parts), Some((901, 602)));
        // what comes after the last part is not one
        let mut more = webp(&[(b"VP8 ", &lossy(901, 602))]);
        more.extend(b"\0\0\0\0\0");
        assert_eq!(size_of(&more), Some((901, 602)));
        // a byte between two parts of a GIF that is not the beginning of one: what comes after it is not known
        let mut odd = gif_with((9, 9), &[(1, 1)]);
        odd.pop();
        odd.extend(&gif_with((9, 9), &[(901, 602)])[18..]);
        assert_eq!(size_of(&odd), None);
        // cut short, or not a picture
        for bytes in [
            &jpeg[..20],
            &gif(9, 9)[..9],
            b"\x89PNG\r\n\x1a\n",
            b"RIFF\0\0\0\0WEBPVP8 ",
            b"RIFF\0\0\0\0WEBPVP8 \x0a\0\0\0\0\0\0",
            b"text",
            b"",
        ] {
            assert_eq!(size_of(bytes), None);
        }
    }

    #[test]
    fn what_was_left_half_written_goes_after_some_time() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        for name in ["a.12-0.part", "b.12-1.part", "c.png", "c.small.png"] {
            fs::write(at(name), "it").unwrap();
        }
        let long_ago = SystemTime::now() - HALF_STAYS * 2;
        for name in ["a.12-0.part", "c.png"] {
            let file = fs::File::options().append(true).open(at(name)).unwrap();
            file.set_modified(long_ago).unwrap();
        }
        remove_halves(dir.path());
        let left = ["a.12-0.part", "b.12-1.part", "c.png", "c.small.png"].map(|name| at(name).exists());
        assert_eq!(
            left,
            [false, true, true, true],
            "only the one that nobody writes any more"
        );
    }

    #[test]
    fn the_cover_above_the_folders_of_the_discs_is_theirs() {
        gstreamer::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let sound = |folder: &str| {
            let sound = dir.path().join(folder).join("1.flac");
            fs::create_dir_all(sound.parent().unwrap()).unwrap();
            fs::write(&sound, "no sound").unwrap();
            sound
        };
        let (disc, other) = (sound("album/CD1"), sound("album/Extras"));
        assert_eq!(for_card(&cache, &disc), None);
        // it came later, and only to the folder above
        draw(&dir.path().join("album/cover.png"), (640, 320));
        let shown = Pixbuf::from_file(for_card(&cache, &disc).expect("the one above")).unwrap();
        assert_eq!((shown.width(), shown.height()), (320, 160));
        assert_eq!(for_card(&cache, &other), None, "it is not a folder of a disc");
        // the one of the disc itself is first
        draw(&dir.path().join("album/CD1/cover.png"), (320, 320));
        let shown = Pixbuf::from_file(for_card(&cache, &disc).unwrap()).unwrap();
        assert_eq!((shown.width(), shown.height()), (320, 320));
    }

    #[test]
    fn the_copies_for_the_cards_are_made_once_and_take_no_more_than_their_room() {
        gstreamer::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let album = |n: usize| dir.path().join(format!("album {n:02}"));
        let (mut sizes, room) = (Vec::new(), 120_000);
        for n in 0..12 {
            fs::create_dir(album(n)).unwrap();
            // a file that carries nothing: the cover is the one of the folder
            fs::write(album(n).join("1.flac"), "no sound").unwrap();
            let picture = Pixbuf::new(gtk4::gdk_pixbuf::Colorspace::Rgb, false, 8, 900, 600).unwrap();
            for at in 0..900 * 600 {
                let grain = (at * 7919 + n * 104_729) as u32;
                picture.put_pixel(
                    (at % 900) as u32,
                    (at / 900) as u32,
                    grain as u8,
                    (grain >> 8) as u8,
                    9,
                    255,
                );
            }
            picture.savev(album(n).join("cover.png"), "png", &[]).unwrap();
            let card = card_within(&cache, &album(n).join("1.flac"), room).unwrap();
            let shown = Pixbuf::from_file(&card).unwrap();
            assert_eq!((shown.width(), shown.height()), (320, 213));
            sizes.push(fs::metadata(&card).unwrap().len());
            let taken: u64 = fs::read_dir(cache.join("cards"))
                .unwrap()
                .map(|file| file.unwrap().metadata().unwrap().len())
                .sum();
            assert!(taken <= room, "{taken}");
            assert!(card.is_file(), "the one that is shown stays");
        }
        assert!(
            sizes.iter().sum::<u64>() > room,
            "they would take more: {sizes:?}"
        );

        // its colours are those of the cover, also of one that has transparency, which a JPEG cannot keep
        for (n, clear) in [(2, false), (3, true)] {
            let red = Pixbuf::new(gtk4::gdk_pixbuf::Colorspace::Rgb, clear, 8, 400, 400).unwrap();
            red.fill(0xE0_20_30_FF);
            red.savev(album(0).join("cover.png"), "png", &[]).unwrap();
            let sound = album(0).join(format!("{n}.flac"));
            fs::write(&sound, "no sound").unwrap();
            let card = card_within(&cache, &sound, room).unwrap();
            let seen = Pixbuf::from_file(&card).unwrap().read_pixel_bytes()[..3].to_vec();
            assert!(seen[0] > 200 && seen[1] < 60 && seen[2] < 80, "{clear} {seen:?}");
        }

        // it is not made again while nothing changed, nor looked for where there was none
        let last = album(11).join("1.flac");
        let card = card_within(&cache, &last, room).unwrap();
        fs::write(&card, "as it was left").unwrap();
        assert_eq!(card_within(&cache, &last, room), Some(card.clone()));
        assert_eq!(fs::read(&card).unwrap(), b"as it was left");
        let bare = dir.path().join("bare");
        fs::create_dir(&bare).unwrap();
        fs::write(bare.join("1.flac"), "no sound").unwrap();
        assert_eq!(card_within(&cache, &bare.join("1.flac"), room), None);
        assert_eq!(card_within(&cache, &bare.join("1.flac"), room), None);
        // a cover that comes to the folder is found
        fs::copy(album(0).join("cover.png"), bare.join("folder.png")).unwrap();
        assert!(card_within(&cache, &bare.join("1.flac"), room).is_some());
        assert_eq!(card_within(&cache, &dir.path().join("gone/1.flac"), room), None);
    }
}
