//! A source that cannot be moved: the track is read through a named pipe, which GStreamer cannot seek
//! in. A seek is then simply not made: the track goes on from where it was, nothing is thrown away
//! from the device, the position stays true, and the sound is the file's, whole and in order.

mod common;
mod dsdfiles;
use common::*;
use onda_exclusivo::*;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A pipe named `name` in `dir`. The two first times it is opened to read, only the first sixteen bytes
/// of `content` are given (the player looks at the head of a file, twice, before it reads it); the
/// next time, all of it. Each reader gets a pipe of its own: the next one is put in the place before
/// this one is written, so a reader never joins the writer of the one before, however late it closes.
struct Pipe {
    path: PathBuf,
    done: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Pipe {
    fn new(dir: &Path, name: &str, content: Vec<u8>) -> Pipe {
        let path = dir.join(name);
        let next = dir.join(format!("next-{name}"));
        let make = |at: &Path| {
            let made = std::process::Command::new("mkfifo").arg(at).status();
            assert!(made.unwrap().success());
        };
        make(&path);
        let done = Arc::new(AtomicBool::new(false));
        let (flag, at) = (done.clone(), path.clone());
        let thread = std::thread::spawn(move || {
            let mut opened = 0;
            while !flag.load(Ordering::SeqCst) {
                // blocks until someone opens it to read; a reader that goes away early is no error
                if let Ok(mut pipe) = std::fs::OpenOptions::new().write(true).open(&at) {
                    opened += 1;
                    make(&next);
                    std::fs::rename(&next, &at).unwrap();
                    let _ = pipe.write_all(if opened <= 2 { &content[..16] } else { &content });
                }
            }
        });
        Pipe {
            path,
            done,
            thread: Some(thread),
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            // lets a writer that waits for a reader go, whichever pipe it waits at
            while !thread.is_finished() {
                let _ = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(0x800) // O_NONBLOCK
                    .open(&self.path);
                std::thread::sleep(Duration::from_millis(1));
            }
            let _ = thread.join();
        }
    }
}

fn slow(caps: Capabilities) -> Fake {
    let mut fake = Fake::new(caps);
    fake.max_frames = 100;
    fake.write_delay = Duration::from_millis(3);
    fake
}

/// Plays `path`, asks for a seek in the middle, and says what the player and the device did.
fn play_and_ask(fake: Fake, path: &Path, options: Options, at: u64) -> (Vec<Event>, Vec<u8>, usize, u64) {
    let state = fake.state.clone();
    let player = Player::start_with(Box::new(fake), vec![path.to_path_buf()], options);
    wait_pos(&player, 3000);
    let before = player.position().frames;
    player.seek(0, at);
    let shown = player.position().frames;
    assert!(
        shown >= before && shown < at,
        "the position stays true: it was {before}, the seek asked for {at}, it shows {shown}"
    );
    let events = finish(&player);
    let state = state.lock().unwrap();
    (events, state.received[0].clone(), state.discarded, before)
}

fn assert_went_on(events: &[Event], opens: usize, discarded: usize, what: &str) {
    assert_eq!(
        events.last(),
        Some(&Event::Ended(EndReason::QueueDone)),
        "{what}: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::TrackFailed { .. } | Event::Underrun { .. })),
        "{what}: the track did not fail: {events:?}"
    );
    assert!(
        events.contains(&Event::TrackFinished { index: 0 }),
        "{what}: {events:?}"
    );
    assert_eq!(opens, 1, "{what}");
    assert_eq!(discarded, 0, "{what}: nothing was thrown away from the device");
}

#[test]
fn a_seek_in_a_pcm_file_that_cannot_be_moved_is_not_made_and_the_track_goes_on() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let values = pattern(16, 2, 14000, 7);
    let file = dir.path().join("regular.wav");
    write_wav(&file, &values, 16, 44100, 2);
    let pipe = Pipe::new(dir.path(), "piped.wav", std::fs::read(&file).unwrap());
    let fake = slow(caps(&[Sample::S16], &[44100], &[2]));
    let state = fake.state.clone();
    let (events, received, discarded, _) = play_and_ask(fake, &pipe.path, Options::default(), 12000);
    assert_went_on(&events, state.lock().unwrap().opens.len(), discarded, "PCM");
    assert_same(
        &values,
        &from_bytes(&received, Sample::S16),
        "PCM: what the device got is the file, whole and in order",
    );
}

#[test]
fn a_seek_in_a_dsd_file_read_through_gstreamer_that_cannot_be_moved_is_not_made() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let sound = dsdfiles::bits(2, 8003, 11);
    let file = dir.path().join("regular.dsf");
    dsdfiles::write_dsf(&file, &sound, 2822400, true);
    let pipe = Pipe::new(dir.path(), "piped.dsf", std::fs::read(&file).unwrap());
    let mut capabilities = caps(&[Sample::S16], &[44100, 88200, 176400, 352800, 705600], &[1, 2]);
    capabilities.dsd = vec![DsdLayout::U8];
    let mut fake = slow(capabilities);
    fake.max_frames = 100;
    let state = fake.state.clone();
    let (events, received, discarded, _) = play_and_ask(fake, &pipe.path, Options { dop: false }, 5000);
    assert_went_on(&events, state.lock().unwrap().opens.len(), discarded, "DSD");
    let got = dsdfiles::unregroup(&received, 2, 1, false);
    let (bits, differ) = dsdfiles::compare(&dsdfiles::padded(&sound, 1), &got);
    assert_eq!(differ, 0, "DSD: {differ} of {bits} bits differ");
    assert!(bits >= 2 * 8003 * 8, "DSD: the whole file arrived");
}
