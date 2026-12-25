//! Covers: the one a file carries or one that lies in its folder, kept as a copy in Onda's own cache
//! folder so a program on the bus (a desktop's media widget) can be handed a `file://` address of a file that stays.
//! The person's files and folders are only read.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use gtk4::gdk_pixbuf::Pixbuf;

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

/// Keeps `bytes` as a file in `cache` (named by what is in it, so one cover is kept once), with a small copy
/// beside it, and gives its path.
pub fn keep(cache: &Path, bytes: &[u8], extension: &str) -> io::Result<PathBuf> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    bytes.hash(&mut hasher);
    let path = cache.join(format!("{:016x}-{}.{extension}", hasher.finish(), bytes.len()));
    if !path.is_file() {
        fs::create_dir_all(cache)?;
        // written whole to a name of its own and moved in: a reader never sees half a picture
        let part = path.with_extension("part");
        fs::write(&part, bytes)?;
        fs::rename(&part, &path)?;
    }
    let small = small(&path);
    if !small.is_file()
        && let Ok(picture) = Pixbuf::from_file_at_scale(&path, SMALL, SMALL, true)
    {
        // without it the cover itself is drawn
        let part = small.with_extension("part");
        if picture.savev(&part, "png", &[]).is_ok() {
            let _ = fs::rename(&part, &small);
        }
    }
    Ok(path)
}

/// A copy in `cache` of the cover file `source`.
pub fn keep_file(cache: &Path, source: &Path) -> io::Result<PathBuf> {
    let bytes = fs::read(source)?;
    let ext = extension_of_bytes(&bytes).ok_or_else(|| io::Error::other("not a picture Onda keeps"))?;
    keep(cache, &bytes, ext)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 1, 2, 3];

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
}
