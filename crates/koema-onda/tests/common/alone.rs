//! What the tests on one processor share.

use std::{
    io::Write,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

unsafe extern "C" {
    fn sched_getcpu() -> i32;
    fn sched_setaffinity(thread: i32, size: usize, processors: *const u64) -> i32;
}

pub fn stay_on_one_processor() {
    let mut only = [0u64; 16];
    // SAFETY: it reads the mask, which outlives the call, and no more than its size
    unsafe {
        let here = usize::try_from(sched_getcpu()).unwrap();
        only[here / 64] = 1 << (here % 64);
        assert_eq!(sched_setaffinity(0, size_of_val(&only), only.as_ptr()), 0);
    }
}

/// Ends the program when a file is not answered for: threads that hold each other never let a test fail.
pub fn guard() -> Arc<AtomicU64> {
    let answers = Arc::new(AtomicU64::new(0));
    let seen = answers.clone();
    std::thread::spawn(move || {
        let mut last = u64::MAX;
        loop {
            let now = seen.load(Ordering::Relaxed);
            if now == last {
                // straight out: what a test prints is kept until it ends
                let _ = writeln!(std::io::stderr(), "no answer after {now} files");
                std::process::abort();
            }
            last = now;
            std::thread::sleep(Duration::from_secs(30));
        }
    });
    answers
}
