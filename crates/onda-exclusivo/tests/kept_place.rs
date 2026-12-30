//! The place kept when the device goes away is the one of the last sound that was heard, never one ahead,
//! whatever the format it takes: a pulled converter takes buffer after buffer before it says it is gone.

mod common;
mod dsdfiles;
mod holding;

use common::*;
use holding::Holding;
use onda_exclusivo::*;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

/// How long the songs are, and how much of them is heard before the cable is pulled.
const SECONDS: usize = 14;
const HEARD: f64 = 3.5;

fn device(samples: &[Sample], dsd: &[DsdLayout], rate: u32) -> Holding {
    let device = Holding::default();
    device.accept(Capabilities {
        dsd: dsd.to_vec(),
        ..caps(samples, &[rate], &[2])
    });
    device
}

fn hear(device: &Holding, frames: usize) {
    let end = Instant::now() + Duration::from_secs(20);
    let mut left = frames;
    while left > 0 {
        left -= device.play(left);
        assert!(Instant::now() < end, "the sound does not go on");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn wait_until_full(device: &Holding) {
    let end = Instant::now() + Duration::from_secs(20);
    while !device.full() {
        assert!(Instant::now() < end, "the device is never full");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// What `then` does to the device when it is full, with the player held still.
fn while_held(device: &Holding, then: impl FnOnce()) {
    wait_until_full(device);
    device.hold_at(0);
    device.wait_until_held();
    then();
    device.let_go();
}

fn start(device: &Holding, files: Vec<PathBuf>) -> Player {
    Player::start_with(Box::new(device.clone()), files, Options { dop: true })
}

fn seconds(player: &Player) -> f64 {
    let at = player.position();
    at.frames as f64 / f64::from(at.rate)
}

/// Plays `path` on `device` (which runs at `rate`), pulls the cable and answers the second kept.
fn kept(device: &Holding, path: &Path, rate: u32) -> f64 {
    let player = start(device, vec![path.into()]);
    hear(device, (HEARD * f64::from(rate)) as usize);
    while_held(device, || device.pull(2));
    let events = finish(&player);
    let Some(Event::Ended(EndReason::DeviceLost { .. })) = events.last() else {
        panic!("{events:?}");
    };
    seconds(&player)
}

#[test]
fn the_place_kept_is_the_one_heard_in_every_format() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let mut wrong = Vec::new();
    let mut check = |what: String, kept: f64| {
        if (kept - HEARD).abs() > 0.001 {
            wrong.push(format!("{what}: kept {kept:.3} s"));
        }
    };
    for (bits, sample) in [
        (16, Sample::S16),
        (16, Sample::S24),
        (16, Sample::S24In32),
        (16, Sample::S32),
        (24, Sample::S24),
        (24, Sample::S32),
    ] {
        for rate in [44100, 96000] {
            let path = dir.path().join(format!("{bits}-{rate}.wav"));
            let song = pattern(bits, 2, rate as usize * SECONDS, 7);
            write_wav(&path, &song, bits, rate, 2);
            let kept = kept(&device(&[sample], &[], rate), &path, rate);
            check(format!("{bits} bits at {rate} in {sample:?}"), kept);
        }
    }
    // DSD64: the bytes of a second of one channel
    let second = 2_822_400 / 8;
    let path = dir.path().join("a.dsf");
    dsdfiles::write_any(&path, &dsdfiles::bits(2, second * SECONDS, 8), 2_822_400);
    for (sample, rate) in [(Sample::S24, 176_400), (Sample::S32, 176_400)] {
        let kept = kept(&device(&[sample], &[], rate), &path, rate);
        check(format!("DoP in {sample:?}"), kept);
    }
    for (layout, bytes) in [(DsdLayout::U8, 1), (DsdLayout::U16Le, 2), (DsdLayout::U32Be, 4)] {
        let rate = (second / bytes) as u32;
        let kept = kept(&device(&[], &[layout], rate), &path, rate);
        check(format!("DSD in {layout:?}"), kept);
    }
    assert!(wrong.is_empty(), "heard {HEARD} s: {wrong:#?}");
}

fn song(dir: &Path, seconds: usize) -> PathBuf {
    let path = dir.join(format!("{seconds}.wav"));
    write_wav(&path, &pattern(16, 2, 44100 * seconds, 9), 16, 44100, 2);
    path
}

/// A device that cannot pause plays on in the pause. Pulled then, it is made ready again when the person
/// goes on, and takes sound: what it held in the pause was not heard.
#[test]
fn a_device_pulled_in_a_pause_it_cannot_make_keeps_the_place() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let device = device(&[Sample::S16], &[], 44100);
    device.cannot_pause();
    let player = start(&device, vec![song(dir.path(), SECONDS)]);
    hear(&device, 3 * 44100);
    wait_pos(&player, 3 * 44100);
    // (a paused player gives it nothing more: it plays on with what it holds)
    wait_until_full(&device);
    player.pause();
    events_until(&player, |e| matches!(e, Event::Paused));
    // it plays on in the pause, and is pulled with a part of it left
    hear(&device, 4410);
    device.pull(2);
    player.resume();
    finish(&player);
    assert_eq!(player.position().frames, 3 * 44100);
}

/// A device that cannot pause plays all it holds in the pause. When the person goes on, the song goes on from there:
/// nothing of it is lost, and nothing is heard twice.
#[test]
fn a_pause_that_the_device_cannot_make_loses_nothing_of_the_song() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let device = device(&[Sample::S16], &[], 44100);
    device.cannot_pause();
    let path = song(dir.path(), 6);
    let player = start(&device, vec![path.clone()]);
    hear(&device, 44100);
    wait_until_full(&device);
    player.pause();
    events_until(&player, |e| matches!(e, Event::Paused));
    device.run_dry();
    player.resume();
    // its clock goes on until the end of the song
    let goes = Arc::new(AtomicBool::new(true));
    let (clock, still) = (device.clone(), goes.clone());
    let ticks = std::thread::spawn(move || {
        while still.load(Ordering::Relaxed) {
            clock.play(441);
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let events = finish(&player);
    goes.store(false, Ordering::Relaxed);
    ticks.join().unwrap();
    assert_eq!(events.last(), Some(&Event::Ended(EndReason::QueueDone)));
    assert_eq!(player.position().frames, 6 * 44100);
    // (what is before the sound in a WAV file has 44 bytes)
    assert!(
        device.heard() == std::fs::read(path).unwrap()[44..],
        "not the song, once"
    );
}

/// A device that ran dry and plays again is followed again: what it held was heard, or is lost for good.
#[test]
fn a_device_that_ran_dry_and_plays_again_is_followed() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let device = device(&[Sample::S16], &[], 44100);
    let player = start(&device, vec![song(dir.path(), SECONDS)]);
    hear(&device, 3 * 44100);
    wait_pos(&player, 3 * 44100);
    // two seconds are held when it runs dry
    while_held(&device, || device.run_dry());
    hear(&device, 44100);
    wait_pos(&player, 6 * 44100);
    assert_eq!(player.position().frames, 6 * 44100);
}

/// Pulled with only the last piece of the song left to write: it takes that piece, and says that it
/// played it.
#[test]
fn a_device_pulled_before_the_last_piece_does_not_end_the_song() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let device = device(&[Sample::S16], &[], 44100);
    let path = dir.path().join("a.wav");
    // the last piece is a hundredth of a second
    write_wav(&path, &pattern(16, 2, 88200 + 441, 9), 16, 44100, 2);
    let player = start(&device, vec![path]);
    while_held(&device, || device.pull(1));
    let events = finish(&player);
    assert!(
        matches!(events.last(), Some(Event::Ended(EndReason::DeviceLost { .. }))),
        "{events:?}"
    );
    assert_eq!(player.position().frames, 0);
}

/// The player did not look for longer than what the device held: it ran dry by playing all of it, and the
/// song is over.
#[test]
fn a_device_that_ran_dry_by_playing_the_end_ends_the_song() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let device = device(&[Sample::S16], &[], 44100);
    let player = start(&device, vec![song(dir.path(), 1)]);
    device.hold_at(44100);
    device.wait_until_held();
    std::thread::sleep(Duration::from_millis(1100));
    device.run_dry();
    device.let_go();
    let events = finish(&player);
    assert_eq!(events.last(), Some(&Event::Ended(EndReason::QueueDone)));
    assert_eq!(player.position().frames, 44100);
}

/// Pulled when only the last frame of a DSD song, which the song does not fill, is left to write: it
/// takes that frame too.
#[test]
fn a_device_pulled_before_the_last_frame_of_dsd_keeps_the_place() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.dsf");
    let frames = 176_400;
    // two bytes of each channel make a frame: one byte is left over
    dsdfiles::write_any(&path, &dsdfiles::bits(2, 2 * frames + 1, 5), 2_822_400);
    let device = device(&[Sample::S24], &[], frames as u32);
    let player = start(&device, vec![path]);
    device.hold_at(frames);
    device.wait_until_held();
    device.pull(0);
    device.let_go();
    let events = finish(&player);
    assert_eq!(player.position().frames, 0, "{events:?}");
    assert!(
        matches!(events.last(), Some(Event::Ended(EndReason::DeviceLost { .. }))),
        "{events:?}"
    );
}
