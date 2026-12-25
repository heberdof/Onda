//! A film made to name thousands of addresses, each as long as the rest of the file, is told without holding them.

mod common;

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering},
};

use common::*;
use koema_onda::failure::{self, Failure};

static HELD: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

/// The system's memory, with a count of what this program holds and of the most it held.
struct Counted;

// SAFETY: everything is asked of the system's allocator, as it came.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let held = HELD.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        MOST.fetch_max(held, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        HELD.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static MEMORY: Counted = Counted;

#[test]
fn a_film_with_thousands_of_long_addresses_takes_little_memory() {
    setup();
    const SIZE: usize = 64 * 1024;
    let sized = |size: usize| u32::try_from(size).unwrap().to_be_bytes();
    let atom = |kind: &str, body: &[u8]| [&sized(body.len() + 8), kind.as_bytes(), body].concat();
    let to = |address: &str| {
        let head = [&b"\0\0\0\0url "[..], &sized(address.len() + 1)].concat();
        atom("rdrf", &[&head[..], address.as_bytes(), b"\0"].concat())
    };
    let dir = temp();
    let path = path_in(&dir, "filme.mov");
    for (last, expected) in [
        ("http://192.168.0.10/a", Failure::Unsupported(None)),
        ("https://radio.example.com/a", Failure::Elsewhere),
    ] {
        // one address of the house, which a film may have; what looks like thousands more; and the last
        let mut film = atom("moov", &atom("rmra", &atom("rmda", &to("http://192.168.0.10/a"))));
        let last = to(last);
        film.extend(sized(SIZE - film.len()));
        film.extend(b"free");
        while film.len() + 16 + last.len() <= SIZE {
            let rest = SIZE - film.len() - 16;
            film.extend([&b"rdrf\0\0\0\0url "[..], &sized(rest)].concat());
        }
        film.resize(SIZE - last.len(), 0);
        film.extend(last);
        std::fs::write(&path, film).unwrap();
        // what GStreamer holds is not counted here
        let before = HELD.load(Ordering::Relaxed);
        MOST.store(before, Ordering::Relaxed);
        let found = failure::diagnose(&path);
        let most = MOST.load(Ordering::Relaxed) - before;
        assert!(most < 2 * 1024 * 1024, "{most} bytes for a file of {SIZE}");
        assert_eq!(found, expected);
    }
}
