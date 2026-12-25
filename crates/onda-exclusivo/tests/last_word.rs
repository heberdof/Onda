//! When the thread of the player dies, the last ring it gives is heard after its last word: whoever looks
//! at that ring finds that nothing more comes, for nobody will be called again.

mod common;
mod holding;

use common::*;
use holding::Holding;
use onda_exclusivo::{Options, Player};
use std::sync::mpsc::{TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[test]
fn the_last_ring_of_a_thread_that_dies_finds_the_channel_closed() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.wav");
    write_wav(&path, &pattern(16, 2, 44100, 7), 16, 44100, 2);
    let device = Holding::default();
    // the last ring waits here until what it says was looked at
    let (rings, rung) = channel();
    let (go_on, looked) = channel();
    let (rings, looked) = (Mutex::new(rings), Arc::new(Mutex::new(looked)));
    let player = Player::start_guarded(
        Box::new(device.clone()),
        vec![path],
        Options::default(),
        None,
        false,
        move || {
            if std::thread::panicking() {
                rings.lock().unwrap().send(()).unwrap();
                let _ = looked.lock().unwrap().recv_timeout(Duration::from_secs(10));
            }
        },
    );
    device.kill_the_thread();
    rung.recv_timeout(Duration::from_secs(10))
        .expect("the thread dies and rings");
    let end = loop {
        match player.events().try_recv() {
            Ok(_) => {}
            Err(end) => break end,
        }
    };
    go_on.send(()).unwrap();
    assert_eq!(end, TryRecvError::Disconnected);
}
