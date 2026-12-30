//! The folders the library is read from: those of the system for music and for videos until the person changes them, and
//! then the list in Onda's settings file. Here is what adding one and taking one out make of the list; nothing here
//! touches a file of the person.

use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
    sync::{Arc, mpsc::channel},
    time::Duration,
};

use glib::UserDirectory;

use crate::{
    config::{self, Folders, SaveError},
    indexer::{Indexer, NoFolder},
    library::Kept,
};

/// How long a disk may take to tell where a folder is before its path is taken as it is written.
const PATIENCE: Duration = Duration::from_secs(2);

/// Why a folder is not added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// It is the whole home folder of the person, or one that has it inside.
    WholeHome,
    /// It is read already, with this one of the list.
    Within(PathBuf),
}

/// The folders of the library now.
pub fn current(config_home: &Path) -> Result<Folders, SaveError> {
    Ok(config::library_folders(config_home)?.unwrap_or_else(|| Folders {
        list: of_the_system(),
        all: true,
    }))
}

pub fn of_the_system() -> Vec<PathBuf> {
    let folders = [UserDirectory::Music, UserDirectory::Videos];
    let mut folders: Vec<PathBuf> = folders.into_iter().filter_map(glib::user_special_dir).collect();
    // a system with neither may give one folder for both
    folders.dedup();
    folders
}

/// Reads the folders of the library, and goes on with what changes in them. While the list cannot be understood they are
/// those of the system. Then, when something in the list is not understood, and when the system names none, no song
/// leaves the library for being in another place.
pub fn follow(data_home: &Path, home: &Path, config_home: &Path) -> Indexer {
    let (folders, all) = match config::library_folders(config_home) {
        Ok(Some(folders)) => (folders.list, folders.all),
        Ok(None) => {
            let folders = of_the_system();
            let named = !folders.is_empty();
            (folders, named)
        }
        Err(_) => (of_the_system(), false),
    };
    if all {
        Indexer::stay(data_home, home, &folders)
    } else {
        Indexer::stay_with_all(data_home, home, &folders)
    }
}

/// Whether `folder` can be put in the list. One that has another of the list inside can, and does not take its place:
/// taking it out later leaves that one. It looks at the disks: not for the thread of the window.
pub fn check(folders: &[PathBuf], folder: &Path, home: &Path) -> Result<(), Refusal> {
    if whole(&real(folder), &real(home)) {
        return Err(Refusal::WholeHome);
    }
    read_with(folders, folder, home).map_or(Ok(()), |within| Err(Refusal::Within(within)))
}

/// The one of `folders` that `folder` is read with, itself or one it is in. It looks at the disks too.
pub fn read_with(folders: &[PathBuf], folder: &Path, home: &Path) -> Option<PathBuf> {
    let (folder, home) = (real(folder), real(home));
    let reads = |one: &&PathBuf| {
        // (what is written wrong in the list would be looked for in the folder Onda was started in)
        let one = if one.is_absolute() {
            real(one)
        } else {
            return false;
        };
        // the whole home is never read, and neither is what is hidden in a folder
        !whole(&one, &home)
            && folder.strip_prefix(&one).is_ok_and(|inside| {
                let hidden = |part: Component| part.as_os_str().as_encoded_bytes().starts_with(b".");
                !inside.components().any(hidden)
            })
    };
    folders.iter().find(reads).cloned()
}

fn whole(folder: &Path, home: &Path) -> bool {
    home.starts_with(folder)
}

/// Where a folder is, with no link in its path; the path itself, when it is not there or its disk does not answer.
fn real(folder: &Path) -> PathBuf {
    let (tell, told) = channel();
    let at = folder.to_owned();
    // left behind if it gets no answer
    let _ = std::thread::Builder::new().spawn(move || tell.send(at.canonicalize()));
    let answer = told.recv_timeout(PATIENCE).ok().and_then(Result::ok);
    answer.unwrap_or_else(|| folder.to_owned())
}

/// A folder of the list, as the person is to see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub path: PathBuf,
    /// How many files of it are in the library. One in another of the list counts in both.
    pub files: usize,
    /// Why it was not read the last time.
    pub why: Option<NoFolder>,
}

/// The list as it is to be seen, with what the library has and what the last reading `refused`.
pub fn shown(folders: Vec<PathBuf>, kept: &[Arc<Kept>], refused: &[(PathBuf, NoFolder)]) -> Vec<Shown> {
    let show = |path: PathBuf| {
        let within = kept.iter().filter(|kept| kept.song.sound.starts_with(&path));
        Shown {
            files: within.map(|kept| kept.id.0).collect::<HashSet<_>>().len(),
            why: refused
                .iter()
                .find(|(folder, _)| *folder == path)
                .map(|(_, why)| *why),
            path,
        }
    };
    folders.into_iter().map(show).collect()
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::symlink};

    use super::*;
    use crate::library::Song;

    /// A home with music in it, and a disk outside it.
    fn places() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let all = tempfile::tempdir().unwrap();
        let at = |path: &str| all.path().join(path);
        for folder in [
            "home/Music/Rio",
            "home/Music/.hidden",
            "home/Musicals",
            "disk/songs",
        ] {
            fs::create_dir_all(at(folder)).unwrap();
        }
        let (home, music, songs) = (at("home"), at("home/Music"), at("disk/songs"));
        (all, home, music, songs)
    }

    #[test]
    fn a_folder_is_added_once_and_not_with_one_that_reads_it() {
        let (all, home, music, songs) = places();
        let list = [music.clone(), songs.clone()];
        assert_eq!(check(&list[..1], &songs, &home), Ok(()));
        let refused = |folder: &Path| check(&list, folder, &home).unwrap_err();
        assert_eq!(refused(&songs), Refusal::Within(songs.clone()));
        assert_eq!(refused(&music.join("Rio")), Refusal::Within(music.clone()));
        // by another path
        let link = all.path().join("link");
        symlink(&songs, &link).unwrap();
        assert_eq!(refused(&link), Refusal::Within(songs.clone()));
        // what begins with the same letters is another folder, and what is hidden is not read with the one it is in
        for other in [home.join("Musicals"), music.join(".hidden")] {
            assert_eq!(check(&list, &other, &home), Ok(()), "{other:?}");
        }
    }

    #[test]
    fn the_whole_home_is_not_added_and_reads_nothing_when_the_system_gives_it() {
        let (all, home, music, _) = places();
        let link = all.path().join("link");
        symlink(&home, &link).unwrap();
        for whole in [&home, &link, all.path(), Path::new("/")] {
            assert_eq!(check(&[], whole, &home), Err(Refusal::WholeHome), "{whole:?}");
        }
        assert_eq!(check(std::slice::from_ref(&home), &music, &home), Ok(()));
    }

    #[test]
    fn the_outer_folder_does_not_take_the_place_of_the_inner_one() {
        let (_all, home, music, _) = places();
        let rio = music.join("Rio");
        assert_eq!(check(std::slice::from_ref(&rio), &music, &home), Ok(()));
        let both = [rio.clone(), music.clone()];
        // the inner one, taken out, is still read with the outer
        assert_eq!(read_with(&both[1..], &rio, &home), Some(music.clone()));
        assert_eq!(read_with(&both[..1], &music, &home), None);
    }

    #[test]
    fn a_folder_that_is_not_there_is_known_by_its_path() {
        let (_all, home, music, _) = places();
        let away = PathBuf::from("/onda-no-such-disk/songs");
        let list = [away.clone(), music];
        assert_eq!(read_with(&list, &away.join("Rio"), &home), Some(away));
        // one written with no whole path is nowhere, and not where the program was started
        let here = std::env::current_dir().unwrap();
        assert_eq!(read_with(&["src".into()], &here.join("src"), &home), None);
    }

    #[test]
    fn a_file_counts_once_in_each_folder_it_is_in_and_a_missing_one_keeps_its_count() {
        let kept = |file: i64, place: i64, sound: &str| {
            Arc::new(Kept {
                id: (file, place),
                added: 0,
                song: Song {
                    sound: sound.into(),
                    ..Song::default()
                },
            })
        };
        // the first two are of one sheet
        let kept = [
            kept(1, 0, "/m/Rio/disc.flac"),
            kept(1, 1, "/m/Rio/disc.flac"),
            kept(2, 0, "/m/a.mp3"),
            kept(3, 0, "/music/b.mp3"),
        ];
        let folders = ["/m", "/m/Rio", "/v"].map(PathBuf::from);
        let refused = [
            (folders[1].clone(), NoFolder::Missing),
            (folders[2].clone(), NoFolder::WholeHome),
        ];
        let shown = shown(folders.to_vec(), &kept, &refused);
        let seen: Vec<_> = shown.iter().map(|one| (one.files, one.why)).collect();
        assert_eq!(
            seen,
            [
                (2, None),
                (1, Some(NoFolder::Missing)),
                (0, Some(NoFolder::WholeHome))
            ]
        );
    }
}
