//! Services a test starts that die with the test program, by any exit: an abort, a signal or the
//! memory ceiling run no `Drop`, and the kernel does the ending instead (`PR_SET_PDEATHSIG`).
//! Every helper that starts something that stays calls [`SpawnTied::spawn_tied`] where it would
//! call `spawn`.
//!
//! `prctl(2)`: the signal comes when the *thread* that created the child ends, not the process.
//! The test harness runs each test on a thread of its own, and a child that outlives that thread
//! would be lost mid-run, so every child is created by one thread that lives as long as the
//! process does.
//!
//! Only the child itself is tied (the setting is not inherited by its own children): a service
//! that starts another one that stays must be started through this too.

use std::{
    io,
    os::unix::process::{CommandExt, parent_id},
    process::{Child, Command},
    sync::{Mutex, OnceLock, mpsc},
    thread,
};

unsafe extern "C" {
    fn prctl(option: i32, ...) -> i32;
}

const PR_SET_PDEATHSIG: i32 = 1;
const SIGKILL: u64 = 9;

type Job = (Command, mpsc::Sender<io::Result<Child>>);

pub trait SpawnTied {
    /// `spawn`, with the child killed when the test program ends. The command is taken whole:
    /// what is left of it is the bare program, so a second run needs a new command.
    fn spawn_tied(&mut self) -> io::Result<Child>;
}

impl SpawnTied for Command {
    fn spawn_tied(&mut self) -> io::Result<Child> {
        static SPAWNER: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();
        let spawner = SPAWNER.get_or_init(|| {
            let (jobs, queue) = mpsc::channel::<Job>();
            thread::spawn(move || {
                for (mut command, back) in queue {
                    let _ = back.send(command.spawn());
                }
            });
            Mutex::new(jobs)
        });
        let program = self.get_program().to_owned();
        let mut command = std::mem::replace(self, Command::new(program));
        let parent = std::process::id();
        // SAFETY: only async-signal-safe calls run between fork and exec
        unsafe {
            command.pre_exec(move || {
                if prctl(PR_SET_PDEATHSIG, SIGKILL) != 0 {
                    return Err(io::Error::last_os_error());
                }
                // the program may have ended between the fork and the prctl
                if parent_id() != parent {
                    // "no such process", built without allocating: malloc is not safe here
                    return Err(io::Error::from_raw_os_error(3));
                }
                Ok(())
            });
        }
        let (back, answer) = mpsc::channel();
        spawner.lock().unwrap().send((command, back)).unwrap();
        answer.recv().unwrap()
    }
}
