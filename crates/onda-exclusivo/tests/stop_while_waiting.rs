mod common;
use common::*;
use onda_exclusivo::*;
use std::time::{Duration, Instant};

/// A device that stays busy: asked what it accepts, it waits as the real output waits for a busy
/// card, asking between tries whether the player was stopped, for at most five seconds.
struct Busy {
    stopped: Option<Stopped>,
}

impl Output for Busy {
    fn give_up_when(&mut self, stopped: Stopped) {
        self.stopped = Some(stopped);
    }

    fn capabilities(&mut self, _file_rate: u32) -> Result<Capabilities, DeviceError> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if self.stopped.as_ref().is_some_and(|stopped| stopped()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(DeviceError::new(DeviceErrorKind::Other, "busy"))
    }

    fn open(&mut self, _format: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        unreachable!("never opened: it is always busy")
    }
}

/// Stopping the player while it waits for a busy device does not wait for the device: the player
/// tells the output it was stopped, and is gone at once.
#[test]
fn stopping_while_the_device_is_busy_does_not_wait_for_it() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.wav");
    write_wav(&path, &pattern(16, 2, 4410, 1), 16, 44100, 2);
    let player = Player::start(Box::new(Busy { stopped: None }), vec![path]);
    // the thread is in the wait
    std::thread::sleep(Duration::from_millis(200));
    let start = Instant::now();
    drop(player);
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "the player was gone only after {:?}",
        start.elapsed()
    );
}
