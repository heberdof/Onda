//! The one folder a test binary makes in the temporary folder. Everything else it makes goes inside
//! (`std::env::temp_dir()` answers a folder in it), so a normal end removes one folder, and the next
//! run removes the one of a run that was killed.

use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

const PREFIX: &str = "onda-test-";
/// The file of the folder that its process holds locked for as long as it lives.
const IN_USE: &str = "in-use";
/// Where a test program started by another one puts its sockets: its own folder is inside the folder of
/// the first, too deep for the path of a socket.
pub const SOCKETS: &str = "ONDA_TEST_SOCKETS";
/// The bytes the system takes in the path of a socket.
const SOCKET_PATH: usize = 107;

static ROOT: OnceLock<(PathBuf, File)> = OnceLock::new();

unsafe extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}

/// The folder of this process.
pub fn root() -> PathBuf {
    ROOT.get().expect("the barrier was set first").0.clone()
}

/// Where the sockets of this process go: its folder, or the one it was given.
pub fn sockets() -> PathBuf {
    std::env::var_os(SOCKETS).map_or_else(root, PathBuf::from)
}

/// A new folder for sockets, with a name as short as can be.
pub fn socket_folder() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let folder = sockets().join(NEXT.fetch_add(1, Ordering::SeqCst).to_string());
    std::fs::create_dir(&folder).unwrap();
    folder
}

/// Says in plain words that the path of a socket is too long: the service would only not start.
pub fn assert_socket_fits(socket: &Path) {
    let long = socket.as_os_str().len();
    assert!(
        long <= SOCKET_PATH,
        "the temporary folder has too long a path: the socket {} has {long} bytes and the system takes \
         {SOCKET_PATH}; set TMPDIR to a path at least {} bytes shorter",
        socket.display(),
        long - SOCKET_PATH
    );
}

/// Removes what dead runs left in the temporary folder, makes the folder of this process, and has the
/// temporary folder of the process be inside it. Answers the temporary folder it was given.
///
/// # Safety
/// It changes the environment: called once, before any other thread reads it.
pub unsafe fn make() -> PathBuf {
    let shared = std::env::temp_dir();
    sweep(&shared);
    let made = ROOT.get_or_init(|| locked_folder(&shared));
    let inside = made.0.join("tmp");
    std::fs::create_dir(&inside).unwrap();
    // SAFETY: as the caller promises; the callback only removes a folder.
    unsafe {
        std::env::set_var("TMPDIR", inside);
        // the test harness leaves through `exit`, which runs this
        atexit(remove);
    }
    shared
}

extern "C" fn remove() {
    if let Some((root, _lock)) = ROOT.get() {
        let _ = std::fs::remove_dir_all(root);
    }
}

fn locked_folder(shared: &Path) -> (PathBuf, File) {
    for _ in 0..100 {
        let root = tempfile::Builder::new()
            .prefix(PREFIX)
            .tempdir_in(shared)
            .unwrap()
            .keep();
        // another run may sweep the folder before its lock is held: then it is gone, and one more is made
        if let Ok(lock) = File::create_new(root.join(IN_USE))
            && lock.lock().is_ok()
            && root.join(IN_USE).exists()
        {
            return (root, lock);
        }
    }
    panic!("no private folder could be made in {}", shared.display());
}

/// Removes the folders whose lock is free: the system lets go of it however the process ends. The number
/// of a process would not do: a run in a pid namespace of its own shares the temporary folder and is not
/// seen in /proc.
fn sweep(shared: &Path) {
    for entry in std::fs::read_dir(shared).into_iter().flatten().flatten() {
        if !entry.file_name().to_string_lossy().starts_with(PREFIX) {
            continue;
        }
        let folder = entry.path();
        match File::open(folder.join(IN_USE)) {
            // held until the folder is gone, so that two runs do not remove the same one
            Ok(lock) => {
                if lock.try_lock().is_ok() {
                    let _ = std::fs::remove_dir_all(&folder);
                }
            }
            // without the file: one being made, or cut while it was made (empty), or of the tests of
            // before, which had no lock (a day old, no run is that long)
            Err(_) => {
                let _ = std::fs::remove_dir(&folder);
                let old = entry
                    .metadata()
                    .and_then(|about| about.modified())
                    .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > Duration::from_secs(86_400)));
                if old {
                    let _ = std::fs::remove_dir_all(&folder);
                }
            }
        }
    }
}
