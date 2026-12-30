//! What tells the library that something changed in its folders while Onda is open. It only says when to look again:
//! what is there, and what is not, the look at the folders tells.
//!
//! The kernel tells it (inotify), with one watch for each folder: no file is open for it, a disk with watches can be
//! taken out, and nothing runs while nothing changes. A folder that another disk is connected to says nothing about
//! it, so the list of the disks in use is listened to as well.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use gio::{Cancellable, prelude::*};
use glib::MainContext;

use crate::{
    inotify::{ATTRIB, CLOSE_WRITE, CREATE, DELETE, IS_FOLDER, Inotify, MODIFY, MOVED_FROM, MOVED_TO, Waker},
    scan,
};

/// Something came to a folder or went from it, by its name.
const COMES_AND_GOES: u32 = MOVED_FROM | MOVED_TO | CREATE | DELETE;

/// When what changed is looked at.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// So long after the last change. A file that changed less than this ago may still be being copied.
    pub quiet: Duration,
    /// At most so long after the first one, when there is no end to them.
    pub longest: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            quiet: Duration::from_secs(2),
            longest: Duration::from_secs(60),
        }
    }
}

/// Why the changes in a folder are not told: they are seen at the next opening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoWatch {
    /// It is on another computer, which does not tell.
    Network,
    /// The system has no more watches to give to the programs of this person.
    NoneLeft,
    /// The system refused, for another reason.
    Refused,
    /// It gave no answer in time.
    Silent,
}

impl NoWatch {
    fn of(error: &io::Error) -> Self {
        // ENOSPC is of the watches; EMFILE and ENFILE, of what they are asked by
        match error.raw_os_error() {
            Some(28 | 24 | 23) => Self::NoneLeft,
            _ => Self::Refused,
        }
    }
}

pub(crate) struct Watch {
    context: MainContext,
    /// When the first and the last thing not looked at yet happened.
    first: Cell<Option<Instant>>,
    last: Cell<Option<Instant>>,
    /// The paths it was about.
    paths: HashSet<PathBuf>,
    /// The folders that came.
    new: Vec<PathBuf>,
    inside: Result<Inotify, NoWatch>,
    /// The folders of the library that are watched, with the disk of each, its number there and that of its watch.
    folders: HashMap<PathBuf, ((u64, u64), i32)>,
    /// Those that were seen in this look and are not.
    refused: HashMap<PathBuf, NoWatch>,
    /// All those that were seen in this look.
    seen: HashSet<PathBuf>,
    /// The folders that those of the library are in: one that is missing may come.
    outside: Result<Inotify, NoWatch>,
    above: HashMap<PathBuf, i32>,
    /// The folders of the library, as they were given.
    given: Vec<PathBuf>,
    disks: HashSet<String>,
    disks_changed: Rc<Cell<bool>>,
    listening: Result<Waker, NoWatch>,
}

impl Watch {
    /// `context` is the one of the thread that calls this, and where it waits.
    pub fn new(context: MainContext, given: &[PathBuf]) -> Self {
        let disks_changed = Rc::<Cell<bool>>::default();
        let mounts = fs::File::open(MOUNTS).map_err(|error| NoWatch::of(&error));
        let listening = mounts.map(|mounts| Waker::when_it_changes(&context, mounts, disks_changed.clone()));
        Self {
            first: Cell::default(),
            last: Cell::default(),
            paths: HashSet::new(),
            new: Vec::new(),
            inside: Inotify::new(&context, MODIFY | ATTRIB | CLOSE_WRITE | COMES_AND_GOES)
                .map_err(|error| NoWatch::of(&error)),
            refused: HashMap::new(),
            folders: HashMap::new(),
            seen: HashSet::new(),
            outside: Inotify::new(&context, COMES_AND_GOES).map_err(|error| NoWatch::of(&error)),
            above: HashMap::new(),
            given: given.to_vec(),
            disks: disks(),
            disks_changed,
            listening,
            context,
        }
    }

    /// What was heard until now is being looked at. The paths it was about.
    pub fn begin(&mut self) -> HashSet<PathBuf> {
        self.hear();
        self.seen.clear();
        self.refused.clear();
        self.first.take();
        self.last.take();
        std::mem::take(&mut self.paths)
    }

    /// Watches a folder of the library. What happens in it from now on is told: it is to be listed after this.
    pub fn add(&mut self, folder: &Path, number: (u64, u64)) {
        self.seen.insert(folder.to_owned());
        let inside = match &mut self.inside {
            Ok(inside) => inside,
            Err(why) => {
                self.refused.insert(folder.to_owned(), *why);
                return;
            }
        };
        if let Some((before, watch)) = self.folders.get(folder).copied() {
            if before == number && inside.is_of(watch, folder) {
                return;
            }
            inside.remove(watch, folder);
            self.folders.remove(folder);
        }
        match inside.add(folder) {
            Ok(watch) => {
                self.folders.insert(folder.to_owned(), (number, watch));
            }
            Err(error) => {
                self.refused.insert(folder.to_owned(), NoWatch::of(&error));
            }
        }
    }

    /// Once the folders were seen: ends the watches of the others, and stands `above` them. Gives the folders that the
    /// system does not watch.
    pub fn settle(&mut self, above: &HashSet<PathBuf>) -> Vec<(PathBuf, NoWatch)> {
        if let Ok(inside) = &mut self.inside {
            let gone = self.folders.extract_if(|folder, _| !self.seen.contains(folder));
            gone.for_each(|(folder, (_, watch))| inside.remove(watch, &folder));
        }
        match &mut self.outside {
            Ok(outside) => {
                let gone = self.above.extract_if(|folder, _| !above.contains(folder));
                gone.for_each(|(folder, watch)| outside.remove(watch, &folder));
                for folder in above {
                    // again for one already there: it may be another by now
                    match outside.add(folder) {
                        Ok(watch) => {
                            self.above.insert(folder.clone(), watch);
                        }
                        Err(error) => {
                            self.refused.insert(folder.clone(), NoWatch::of(&error));
                        }
                    }
                }
            }
            Err(why) => self
                .refused
                .extend(above.iter().map(|folder| (folder.clone(), *why))),
        }
        if let Err(why) = &self.listening {
            self.refused.insert(MOUNTS.into(), *why);
        }
        let mut refused: Vec<_> = self.refused.drain().collect();
        refused.sort_by(|one, other| one.0.cmp(&other.0));
        refused
    }

    /// The folders that came since the last time.
    pub fn new_ones(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.new)
    }

    /// There is something left to look at, and nobody may tell of it again.
    pub fn look_again(&self) {
        self.last.set(Some(Instant::now()));
    }

    /// Something came, went, or was closed after being written.
    fn change(&self) {
        self.look_again();
        self.first.set(self.first.get().or(self.last.get()));
    }

    /// Whether a disk came or went.
    pub fn disks_changed(&mut self) -> bool {
        if !self.disks_changed.take() {
            return false;
        }
        let now = disks();
        let changed = now != self.disks;
        self.disks = now;
        if changed {
            self.change();
        }
        changed
    }

    /// Waits until something is heard, or it is time to look. Whether it is.
    pub fn wait(&mut self, pace: Pace) -> bool {
        let Some(last) = self.last.get() else {
            self.context.iteration(true);
            self.hear();
            return false;
        };
        let quiet = last + pace.quiet;
        let longest = self.first.get().map(|first| first + pace.longest);
        let due = longest.map_or(quiet, |longest| quiet.min(longest));
        let left = due.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        // rounded up: it does not wake just before
        let left = left + Duration::from_millis(1);
        let alarm =
            glib::timeout_source_new(left, None, glib::Priority::DEFAULT, || glib::ControlFlow::Break);
        alarm.attach(Some(&self.context));
        self.context.iteration(true);
        alarm.destroy();
        self.hear();
        false
    }

    /// Takes what the kernel told.
    fn hear(&mut self) {
        let outside = self.outside.as_mut().map(Inotify::told);
        for (_, path) in outside.into_iter().flatten() {
            // on the way to a folder of the library
            if path.is_none_or(|path| self.given.iter().any(|given| given.starts_with(&path))) {
                self.change();
            }
        }
        let inside = self.inside.as_mut().map(Inotify::told);
        for (what, path) in inside.unwrap_or_default() {
            // more happened than it could keep: anything may have
            let Some(path) = path else {
                self.change();
                continue;
            };
            let name = path.file_name().unwrap_or_default().as_encoded_bytes();
            let hidden = name.starts_with(b".") && !self.folders.contains_key(&path);
            if hidden || what & (MODIFY | CLOSE_WRITE) != 0 && !scan::is_known(&path) {
                continue;
            }
            if what & MODIFY != 0 {
                // one that is written for hours does not ask for a look by itself
                self.look_again();
            } else {
                self.change();
            }
            if what & IS_FOLDER != 0 && what & (CREATE | MOVED_TO) != 0 {
                self.new.push(path.clone());
            }
            self.paths.insert(path);
        }
    }
}

/// Whether `folder` is on another computer.
pub(crate) fn is_remote(folder: &Path) -> bool {
    let remote = gio::FILE_ATTRIBUTE_FILESYSTEM_REMOTE;
    gio::File::for_path(folder)
        .query_filesystem_info(remote, Cancellable::NONE)
        .is_ok_and(|info| info.boolean(remote))
}

/// Whether the disk of `folder` keeps the number of a file for as long as the file is there. Of one that is not known to,
/// nothing is taken for granted: FAT and some servers number the files again each time they are connected.
pub(crate) fn keeps_numbers(folder: &Path) -> bool {
    let kind = gio::FILE_ATTRIBUTE_FILESYSTEM_TYPE;
    gio::File::for_path(folder)
        .query_filesystem_info(kind, Cancellable::NONE)
        .is_ok_and(|info| {
            let kind = info.attribute_as_string(kind);
            // the first is the name of ext2, ext3 and ext4
            ["ext3/ext4", "btrfs", "xfs", "f2fs"]
                .iter()
                .any(|known| kind.as_deref() == Some(known))
        })
}

/// The kernel's list of what is mounted.
const MOUNTS: &str = "/proc/self/mountinfo";

/// The disks in use, and where.
fn disks() -> HashSet<String> {
    disks_in(&fs::read_to_string(MOUNTS).unwrap_or_default())
}

/// What a program mounts for itself (an AppImage, a container) is no disk.
fn disks_in(mounts: &str) -> HashSet<String> {
    let disk = |line: &&str| {
        let (kind, source) = line
            .split_once(" - ")
            .and_then(|(_, rest)| rest.split_once(' '))
            .unwrap_or_default();
        let source = source.split(' ').next().unwrap_or_default();
        kind == "zfs" || source.starts_with("/dev/") || source.starts_with("//") || source.contains(':')
    };
    mounts.lines().filter(disk).map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_changed_is_in_the_library_in_a_few_seconds() {
        assert_eq!(Pace::default().quiet, Duration::from_secs(2));
    }

    #[test]
    fn a_disk_that_comes_counts_and_what_a_program_mounts_for_itself_does_not() {
        let disk = "90 26 8:17 / /media/A\\040disk rw shared:1 - ext4 /dev/sdb1 rw";
        let server = "91 26 0:60 / /media/music rw shared:2 master:1 - nfs4 server:/music rw";
        let others = "26 1 0:30 / /tmp rw - tmpfs tmpfs rw\n\
                      92 26 0:61 / /tmp/.mount_x ro shared:3 - fuse.app.AppImage app.AppImage ro\n\
                      93 26 0:62 / /merged rw - overlay overlay rw,lowerdir=a:b";
        let pool = "94 26 0:63 / /tank rw shared:4 - zfs tank/music rw";
        let all = disks_in(&format!("{disk}\n{others}\n{server}\n{pool}\n"));
        assert_eq!(all, [disk, server, pool].map(str::to_owned).into());
    }
}
