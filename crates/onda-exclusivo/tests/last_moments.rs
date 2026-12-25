//! The last moments of a track, on a device that holds two seconds of sound.

mod common;
mod holding;

use common::*;
use holding::Holding;
use onda_exclusivo::*;

/// A device that says what it holds only every so often is left to play the end by itself before it
/// runs dry: every frame is heard, once, and nothing after the last.
#[test]
fn the_end_is_whole_on_a_device_that_tells_what_it_holds_in_steps() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for step in [50, 100, 250] {
        // hundredths of a second: longer than the device holds, and shorter
        for lengths in [[300, 250], [307, 15], [30, 100]] {
            let device = Holding::default();
            device.run_in_steps(step);
            let mut files = Vec::new();
            let mut wanted = Vec::new();
            // two rates: the device is closed after each
            for (n, (length, rate)) in lengths.into_iter().zip([44100, 96000]).enumerate() {
                let song = pattern(16, 2, (rate / 100 * length) as usize, 90 + n as u64);
                let path = dir.path().join(format!("{step}-{length}-{n}.wav"));
                write_wav(&path, &song, 16, rate, 2);
                files.push(path);
                wanted.extend(to_bytes(&song, Sample::S16));
            }
            let events = play(device.clone(), &files);
            let what = format!("steps of {step} ms, {lengths:?}");
            assert_eq!(events.last(), Some(&Event::Ended(EndReason::QueueDone)), "{what}");
            assert_eq!(
                device.dry(),
                0,
                "{what}: it ran dry before the end was left to it"
            );
            assert!(
                !events.iter().any(|e| matches!(e, Event::Underrun { .. })),
                "{what}"
            );
            assert!(
                device.heard() == wanted,
                "{what}: every frame once, and nothing old"
            );
        }
    }
}

/// A jump that comes when the last frame of a stretch is written and the track is not left yet is
/// made. The player is held at that point by the device, which it asks what it holds after each write.
#[test]
fn a_jump_between_the_last_write_and_the_end_of_the_track_is_made() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let song = pattern(16, 2, 44100, 95);
    let path = dir.path().join("a.wav");
    write_wav(&path, &song, 16, 44100, 2);
    let piece = |from, to| Piece {
        path: path.clone(),
        span: Some(Span { from, to }),
    };
    let cut = Span::frame_of(37, 44100) as usize;
    let device = Holding::default();
    device.hold_at(cut);
    let tracks = vec![piece(0, Some(37)), piece(37, None)];
    let player = Player::start_guarded(
        Box::new(device.clone()),
        tracks,
        Options::default(),
        None,
        false,
        || {},
    );
    device.wait_until_held();
    assert_eq!(player.seek(0, 1000), Sought::Made);
    device.let_go();
    let mut events = Vec::new();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !matches!(events.last(), Some(Event::Ended(_))) {
        assert!(std::time::Instant::now() < end, "{events:?}");
        device.play(1000);
        events.extend(player.events().try_iter());
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_same(
        &song[2000..],
        &from_bytes(&device.heard(), Sample::S16),
        "from the place asked for, then the second stretch",
    );
}
