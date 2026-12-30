//! The kernel's watch of folders (inotify), and waiting for it in the loop of a thread. All of Onda's calls to the C
//! library for the library's folders are here; what is out of here is safe.
//!
//! It is not GIO's monitor, which says nothing of a folder that the kernel refuses to watch, and keeps the watch of a
//! folder that went to another place until the program ends.

use std::{
    cell::Cell,
    collections::HashMap,
    ffi::{CString, OsStr, c_char, c_int, c_uint, c_void},
    fs,
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
    rc::Rc,
};

use glib::{MainContext, Source, translate::from_glib_full};

// what happened, as `sys/inotify.h` has it
pub const MODIFY: u32 = 0x2;
pub const ATTRIB: u32 = 0x4;
pub const CLOSE_WRITE: u32 = 0x8;
pub const MOVED_FROM: u32 = 0x40;
pub const MOVED_TO: u32 = 0x80;
pub const CREATE: u32 = 0x100;
pub const DELETE: u32 = 0x200;
const DELETE_SELF: u32 = 0x400;
const MOVE_SELF: u32 = 0x800;
const UNMOUNT: u32 = 0x2000;
const OVERFLOW: u32 = 0x4000;
const IGNORED: u32 = 0x8000;
/// It happened to a folder.
pub const IS_FOLDER: u32 = 0x4000_0000;

const ONLY_FOLDERS: u32 = 0x0100_0000;
const NONBLOCK: c_int = 0o4_000;
const CLOEXEC: c_int = 0o2_000_000;

unsafe extern "C" {
    // in the C library and in GLib, which the program already links
    safe fn inotify_init1(flags: c_int) -> c_int;
    fn inotify_add_watch(file: c_int, path: *const c_char, what: u32) -> c_int;
    safe fn inotify_rm_watch(file: c_int, watch: c_int) -> c_int;
    fn g_unix_fd_source_new(file: c_int, condition: c_uint) -> *mut glib::ffi::GSource;
}

/// Wakes the loop of a thread for something about a file, while this lives.
pub struct Waker {
    source: Source,
    file: fs::File,
}

impl Drop for Waker {
    fn drop(&mut self) {
        // before the file closes
        self.source.destroy();
    }
}

impl Waker {
    /// Sets `flag` when the kernel says that a file of its own changed.
    pub fn when_it_changes(context: &MainContext, file: fs::File, flag: Rc<Cell<bool>>) -> Self {
        Self::when(context, file, glib::ffi::G_IO_PRI | glib::ffi::G_IO_ERR, flag)
    }

    fn when(context: &MainContext, file: fs::File, condition: c_uint, flag: Rc<Cell<bool>>) -> Self {
        type Call = unsafe extern "C" fn(c_int, c_uint, *mut c_void) -> c_int;
        unsafe extern "C" fn set(_: c_int, _: c_uint, flag: *mut c_void) -> c_int {
            // SAFETY: the pointer of `Rc::into_raw` below, which `forget` has not taken back yet
            unsafe { &*flag.cast::<Cell<bool>>() }.set(true);
            1
        }
        unsafe extern "C" fn forget(flag: *mut c_void) {
            // SAFETY: called once, by GLib, with the pointer of `Rc::into_raw` below
            drop(unsafe { Rc::from_raw(flag.cast::<Cell<bool>>()) });
        }
        assert!(
            context.is_owner(),
            "the flag is of the thread that waits in `context`"
        );
        // SAFETY: the file is open; the source is new, and this is its only owner
        let source: Source = unsafe { from_glib_full(g_unix_fd_source_new(file.as_raw_fd(), condition)) };
        // SAFETY: GLib takes the callback of any source in this form, and calls that of a file in its own
        let call = unsafe { std::mem::transmute::<Call, unsafe extern "C" fn(*mut c_void) -> c_int>(set) };
        let flag = Rc::into_raw(flag).cast_mut().cast();
        // SAFETY: the pointer is good until `forget`; both are called on the thread of `context` alone, where the
        // `Rc` lives
        unsafe {
            glib::ffi::g_source_set_callback(source.as_ptr(), Some(call), flag, Some(forget));
        }
        source.attach(Some(context));
        Self { source, file }
    }
}

/// Folders watched together. The watches end with this.
pub struct Inotify {
    what: u32,
    waker: Waker,
    /// The path of each folder, by the number of its watch.
    paths: HashMap<c_int, PathBuf>,
}

impl Inotify {
    /// Watches for `what`, and wakes `context` for it.
    pub fn new(context: &MainContext, what: u32) -> io::Result<Self> {
        let file = inotify_init1(NONBLOCK | CLOEXEC);
        if file == -1 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new open file, which nobody else has
        let file = unsafe { fs::File::from_raw_fd(file) };
        Ok(Self {
            what: what | DELETE_SELF | MOVE_SELF | ONLY_FOLDERS,
            waker: Waker::when(context, file, glib::ffi::G_IO_IN, Rc::default()),
            paths: HashMap::new(),
        })
    }

    /// The number of the watch: the same one for a folder already watched, under any name. A link to a folder is
    /// followed.
    pub fn add(&mut self, folder: &Path) -> io::Result<i32> {
        // shortcut: the path was just looked at on a thread that can be left behind, and this is not one. A disk that
        // stops between the two holds whoever calls; then the call goes to such a thread too
        let path = CString::new(folder.as_os_str().as_bytes())?;
        // SAFETY: the path is a string with an end, which is only read
        let watch = unsafe { inotify_add_watch(self.waker.file.as_raw_fd(), path.as_ptr(), self.what) };
        if watch == -1 {
            return Err(io::Error::last_os_error());
        }
        self.paths.insert(watch, folder.to_owned());
        Ok(watch)
    }

    pub fn is_of(&self, watch: i32, folder: &Path) -> bool {
        self.paths.get(&watch).is_some_and(|path| path == folder)
    }

    /// Ends the watch of `folder`, if it is still the one of that path.
    pub fn remove(&mut self, watch: i32, folder: &Path) {
        if self.is_of(watch, folder) {
            self.paths.remove(&watch);
            // it fails if the watch ended by itself
            inotify_rm_watch(self.waker.file.as_raw_fd(), watch);
        }
    }

    /// Everything told until now: what happened, and to which path. No path when there was more than the kernel keeps.
    pub fn told(&mut self) -> Vec<(u32, Option<PathBuf>)> {
        let mut told = Vec::new();
        let mut room = vec![0; 64 * 1024];
        while let Ok(size @ 1..) = (&self.waker.file).read(&mut room) {
            for record in records(&room[..size]) {
                self.take(record, &mut told);
            }
        }
        told
    }

    fn take(&mut self, (watch, what, name): Record, told: &mut Vec<(u32, Option<PathBuf>)>) {
        if what & OVERFLOW != 0 {
            told.push((what, None));
            return;
        }
        // of a watch that ended already
        let Some(folder) = self.paths.get(&watch).cloned() else {
            return;
        };
        if what & (IGNORED | UNMOUNT | DELETE_SELF | MOVE_SELF) != 0 {
            // the path is not of this folder any more, and another one may get the number
            self.remove(watch, &folder);
        }
        let path = if name.is_empty() {
            folder
        } else {
            folder.join(OsStr::from_bytes(name))
        };
        told.push((what, Some(path)));
    }
}

/// The number of a watch, what happened, and the name in that folder of what it happened to.
type Record<'a> = (c_int, u32, &'a [u8]);

/// What the kernel wrote: for each record the number of the watch, what happened, a number that ties two of them, the
/// size of the name; and the name, with zeros after it. It ends at one that is not whole.
fn records(mut left: &[u8]) -> impl Iterator<Item = Record<'_>> {
    std::iter::from_fn(move || {
        let mut word = || {
            let (word, rest) = left.split_first_chunk::<4>()?;
            left = rest;
            Some(u32::from_ne_bytes(*word))
        };
        let (watch, what, _, size) = (word()?, word()?, word()?, word()?);
        let (name, rest) = left.split_at_checked(size as usize)?;
        left = rest;
        let name = name.split(|byte| *byte == 0).next().unwrap_or_default();
        Some((watch as c_int, what, name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(watch: i32, what: u32, name: &[u8]) -> Vec<u8> {
        let words = [watch as u32, what, 0, name.len() as u32];
        let mut record: Vec<u8> = words.iter().flat_map(|word| word.to_ne_bytes()).collect();
        record.extend(name);
        record
    }

    #[test]
    fn what_the_kernel_wrote_is_read_to_the_last_whole_record_wherever_it_is_cut() {
        let first = record(1, CREATE, b"a.mp3\0\0\0");
        let second = record(2, MOVE_SELF, b"");
        let third = record(3, DELETE, b"longer name.flac\0\0\0\0");
        let whole = [&first[..], &second, &third].concat();
        let all: [Record; 3] = [
            (1, CREATE, b"a.mp3"),
            (2, MOVE_SELF, b""),
            (3, DELETE, b"longer name.flac"),
        ];
        for cut in 0..=whole.len() {
            let ends = [first.len(), first.len() + second.len(), whole.len()];
            let there = ends.iter().filter(|end| **end <= cut).count();
            assert_eq!(records(&whole[..cut]).collect::<Vec<_>>(), all[..there], "{cut}");
        }
        // a size that goes past the end of everything
        let mut lies = first;
        lies[12..16].copy_from_slice(&u32::MAX.to_ne_bytes());
        assert_eq!(records(&lies).count(), 0);
    }

    #[test]
    fn a_watch_that_ended_leaves_its_number_and_too_much_at_once_is_told() {
        for what in [IGNORED, UNMOUNT, DELETE_SELF, MOVE_SELF] {
            let folder = tempfile::tempdir().unwrap();
            let context = MainContext::new();
            let _owned = context.acquire().unwrap();
            let mut inotify = Inotify::new(&context, CREATE).unwrap();
            let watch = inotify.add(folder.path()).unwrap();
            let mut told = Vec::new();
            inotify.take((watch, what, b""), &mut told);
            assert_eq!(told, [(what, Some(folder.path().to_owned()))]);
            assert!(!inotify.is_of(watch, folder.path()));
            // the number says nothing now, until it is of another folder
            inotify.take((watch, CREATE, b"a.mp3"), &mut told);
            assert_eq!(told.len(), 1, "{what:x}");
            inotify.take((-1, OVERFLOW, b""), &mut told);
            assert_eq!(told[1], (OVERFLOW, None));
        }
    }
}
