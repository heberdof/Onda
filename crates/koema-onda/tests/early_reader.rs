//! An AIFF file whose reader gives its first sound before `decodebin` has got its pad ready: it is read
//! into the Fila and plays in the shared mode all the same. The thread of `decodebin` is held at exactly
//! that point, by what it says to the log of GStreamer there.

mod common;

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use common::*;
use gstreamer as gst;
use koema_onda::{
    failure::{self, Failure},
    player::{Player, State},
    probe,
    track::Track,
};

/// Holds `decodebin` every time it is about to get the pad of an AIFF reader ready, for long enough for
/// the reader to run ahead. Answers how many times it did.
fn hold_decodebin() -> Arc<AtomicUsize> {
    gst::init().unwrap();
    let held = Arc::new(AtomicUsize::new(0));
    let count = held.clone();
    gst::log::remove_default_log_function();
    gst::log::set_threshold_from_string("decodebin:5", true);
    gst::log::add_log_function(move |_, _, _, function, _, _, message| {
        if function == "expose_pad" && message.get().is_some_and(|m| m.starts_with("pad aiffparse")) {
            count.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    held
}

/// One second of 16 bits, two channels, 44.1 kHz.
fn write_aiff(path: &Path) {
    let sound = [3u8, 232].repeat(2 * 44100);
    let mut file = b"FORM".to_vec();
    file.extend((46 + sound.len() as u32).to_be_bytes());
    file.extend(b"AIFFCOMM\0\0\0\x12\0\x02");
    file.extend(44100u32.to_be_bytes());
    file.extend(b"\0\x10\x40\x0e\xac\x44\0\0\0\0\0\0SSND");
    file.extend((8 + sound.len() as u32).to_be_bytes());
    file.extend([0; 8]);
    file.extend(sound);
    std::fs::write(path, file).unwrap();
}

#[test]
fn an_aiff_file_whose_reader_runs_ahead_is_read_and_plays_in_the_shared_mode() {
    setup();
    let held = hold_decodebin();
    let dir = temp();
    let path = path_in(&dir, "a.aiff");
    write_aiff(&path);

    let mut track = Track::from_path(&path);
    probe::fill(&mut track, &dir.path().join("cache"));
    assert_eq!(held.load(Ordering::SeqCst), 1, "decodebin was not held");
    let read = (track.problem.clone(), track.duration, track.sound.map(|s| s.rate));

    let context = glib::MainContext::new();
    let ((sink, capture), (audio_again, again)) = (sink(), sink());
    context
        .with_thread_default(|| {
            let player = Player::new(sink).unwrap();
            player.append(vec![Track::from_path(&path)]);
            player.play();
            pump(&context, 2500);
            player.stop();
        })
        .unwrap();
    let before = held.load(Ordering::SeqCst);
    assert!(before > 1, "decodebin was not held");
    assert_eq!(
        (read, capture.frames()),
        ((None, Some(1_000_000_000), Some(44100)), 44100),
        "what was read, and the frames that sounded"
    );

    // it reads well: nothing is found wrong with it
    assert_eq!(failure::at_playback(&path), Failure::Other);
    assert_eq!(held.load(Ordering::SeqCst), before + 1, "decodebin was not held");

    // stopped while the first sound waits, and played again
    context
        .with_thread_default(|| {
            let player = Player::new(audio_again).unwrap();
            player.append(vec![Track::from_path(&path)]);
            player.play();
            wait(&context, 5, "decodebin is held", || {
                held.load(Ordering::SeqCst) == before + 2
            });
            player.stop();
            assert_eq!((player.state(), again.frames()), (State::Stopped, 0));
            player.play();
            wait(&context, 10, "all of it", || again.frames() == 44100);
            player.stop();
        })
        .unwrap();
}
