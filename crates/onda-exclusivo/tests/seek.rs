mod common;
use common::*;
use onda_exclusivo::*;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CH: usize = 2;

/// A device that takes every integer size and writes slowly, so that a test has time to seek.
fn slow() -> Fake {
    let mut fake = Fake::new(caps(
        &[Sample::S16, Sample::S24, Sample::S32],
        &[44100, 96000],
        &[2],
    ));
    fake.max_frames = 400;
    fake.write_delay = Duration::from_millis(3);
    fake
}

/// Files without loss, one per way of keeping the sound: (name, bits, rate).
const FILES: [(&str, u32, u32); 8] = [
    ("wav", 16, 44100),
    ("wav", 24, 96000),
    ("wav", 32, 44100),
    ("flac", 16, 44100),
    ("flac", 24, 96000),
    ("wv", 16, 44100),
    ("aiff", 16, 44100),
    ("aiff", 24, 96000),
];

fn make(dir: &Path, name: &str, bits: u32, rate: u32, values: &[i32], tag: &str) -> PathBuf {
    let path = dir.join(format!("{tag}.{name}"));
    match name {
        "wav" => write_wav(&path, values, bits, rate, CH as u32),
        "aiff" => write_aiff(&path, values, bits, rate, CH as u32),
        "wv" => encode_lossy(&path, values, rate, CH as u32, "wavpackenc"),
        _ => encode(&path, values, bits, rate, CH as u32, "flacenc"),
    }
    path
}

/// Checks what one opening received against the file: before the first seek the start of the
/// file; after each one, the file from a frame that was asked for to as far as it was written;
/// after the last, the file from the last frame asked for, to the end.
fn check(values: &[i32], got: &[Vec<u8>], sample: Sample, targets: &[u64], what: &str) {
    let parts: Vec<Vec<i32>> = got.iter().map(|p| from_bytes(p, sample)).collect();
    assert_same(
        &values[..parts[0].len()],
        &parts[0],
        &format!("{what}: before the seek"),
    );
    for (k, part) in parts.iter().enumerate().skip(1) {
        let last = k == parts.len() - 1;
        let from = |t: u64| {
            let a = t as usize * CH;
            a.min(values.len())
        };
        let found = targets
            .iter()
            .filter(|t| !last || **t == *targets.last().unwrap())
            .find(|t| values[from(**t)..].starts_with(part));
        let t = found.unwrap_or_else(|| {
            panic!(
                "{what}: part {k} ({} samples) is not the file from any frame asked {targets:?}",
                part.len()
            )
        });
        assert_same(
            &values[from(*t)..from(*t) + part.len()],
            part,
            &format!("{what}: part {k} from frame {t}"),
        );
        if last {
            assert_eq!(
                from(*t) + part.len(),
                values.len(),
                "{what}: the last part reaches the end of the file"
            );
        }
    }
}

/// One file, seeked in every way the brief names.
fn every_way(path: &Path, values: &[i32], bits: u32, what: &str) {
    let total = (values.len() / CH) as u64;
    let sample = sample_for(bits);
    let run = |name: &str, act: &dyn Fn(&Player, &Mutex<FakeState>), targets: &[u64]| {
        let fake = slow();
        let state = fake.state.clone();
        let player = Player::start(Box::new(fake), vec![path.to_path_buf()]);
        act(&player, &state);
        let events = finish(&player);
        let what = format!("{what}, {name}");
        assert_eq!(
            events.last(),
            Some(&Event::Ended(EndReason::QueueDone)),
            "{what}: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::Underrun { .. } | Event::TrackFailed { .. })),
            "{what}: {events:?}"
        );
        check(values, &parts(&state, 0), sample, targets, &what);
        let s = state.lock().unwrap();
        assert_eq!(s.opens.len(), 1, "{what}: the stream stayed open");
        assert_eq!(s.drained, 1, "{what}");
        (events, s.marks.len())
    };
    let seek = |p: &Player, at: u64| {
        p.seek(0, at);
        let now = p.position().frames;
        assert!(
            now >= at && now < at + 1200,
            "the position follows at once: {now} for {at}"
        );
    };
    let (_, n) = run(
        "forward",
        &|p, _| {
            wait_pos(p, 3000);
            seek(p, 12345)
        },
        &[12345],
    );
    assert_eq!(n, 1);
    run(
        "backward",
        &|p, _| {
            wait_pos(p, 15000);
            seek(p, 777)
        },
        &[777],
    );
    run(
        "to the start",
        &|p, _| {
            wait_pos(p, 5000);
            seek(p, 0)
        },
        &[0],
    );
    run(
        "the last frames",
        &|p, _| {
            wait_pos(p, 2000);
            seek(p, total - 3)
        },
        &[total - 3],
    );
    let (events, _) = run(
        "past the end",
        &|p, _| {
            wait_pos(p, 2000);
            p.seek(0, total + 5000);
        },
        &[total + 5000],
    );
    assert!(
        events.contains(&Event::TrackFinished { index: 0 }),
        "{what}: {events:?}"
    );
    let quick = [1000, 9000, 200, 15000, 12000];
    run(
        "several quickly",
        &|p, _| {
            wait_pos(p, 1000);
            for t in quick {
                p.seek(0, t);
            }
        },
        &quick,
    );
    // Paused: nothing is written, the position is the place asked, and it goes on paused.
    let (events, _) = run(
        "while paused",
        &|p, state| {
            wait_pos(p, 2000);
            p.pause();
            let mut seen = events_until(p, |e| *e == Event::Paused);
            let held = state.lock().unwrap().received[0].len();
            p.seek(0, 4000);
            assert_eq!(p.position().frames, 4000);
            std::thread::sleep(Duration::from_millis(150));
            {
                let s = state.lock().unwrap();
                assert_eq!(s.received[0].len(), held, "nothing is written while paused");
                assert_eq!(s.discarded, 1);
                assert_eq!(s.pauses, vec![true], "it is not paused again");
            }
            assert_eq!(p.position().frames, 4000);
            assert!(p.events().try_recv().is_err(), "no event while paused: {seen:?}");
            p.resume();
            seen.clear();
        },
        &[4000],
    );
    assert_eq!(
        events.iter().filter(|e| **e == Event::Paused).count(),
        0,
        "{events:?}"
    );
    assert!(events.contains(&Event::Resumed));
}

#[test]
fn the_device_receives_the_file_from_the_frame_asked_in_every_format() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for (n, (name, bits, rate)) in FILES.iter().enumerate() {
        let values = pattern(*bits, CH as u32, 24000, 500 + n as u64);
        let path = make(dir.path(), name, *bits, *rate, &values, "a");
        every_way(&path, &values, *bits, &format!("{name} {bits} bits {rate} Hz"));
    }
    print_totals("seek lossless");
}

/// The track after the one being sought: the joint is neither lost nor played from the wrong place.
#[test]
fn a_seek_near_the_joint_and_a_seek_for_the_track_that_was_left() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for (name, bits, rate) in [("flac", 16, 44100), ("wav", 24, 96000)] {
        let a = pattern(bits, CH as u32, 12000, 91);
        let b = pattern(bits, CH as u32, 9000, 92);
        let (pa, pb) = (
            make(dir.path(), name, bits, rate, &a, "a"),
            make(dir.path(), name, bits, rate, &b, "b"),
        );
        let sample = sample_for(bits);
        let what = format!("{name} {bits}");
        let start = || {
            let fake = slow();
            let state = fake.state.clone();
            (Player::start(Box::new(fake), vec![pa.clone(), pb.clone()]), state)
        };
        // Just before the joint: what is left of the first, then the second whole, one opening.
        let (player, state) = start();
        wait_pos(&player, 2000);
        player.seek(0, 11940);
        let events = finish(&player);
        assert_eq!(
            events.last(),
            Some(&Event::Ended(EndReason::QueueDone)),
            "{events:?}"
        );
        let got = parts(&state, 0);
        assert_eq!(got.len(), 2, "{what}");
        assert_same(
            &a[..got[0].len() / sample.bytes()],
            &from_bytes(&got[0], sample),
            &format!("{what}: before"),
        );
        let tail = [&a[11940 * CH..], &b[..]].concat();
        assert_same(
            &tail,
            &from_bytes(&got[1], sample),
            &format!("{what}: the tail and the next track"),
        );
        assert_eq!(state.lock().unwrap().opens.len(), 1);
        // A seek for the first track, asked after the second started, moves nothing.
        let (player, state) = start();
        let mut seen = events_until(&player, |e| matches!(e, Event::TrackStarted { index: 1, .. }));
        player.seek(0, 100);
        seen.extend(finish(&player));
        assert!(
            !seen.iter().any(|e| matches!(e, Event::TrackFailed { .. })),
            "{seen:?}"
        );
        let s = state.lock().unwrap();
        assert_eq!(s.discarded, 0, "{what}: nothing was thrown away");
        assert_same(
            &[&a[..], &b[..]].concat(),
            &from_bytes(&s.received[0], sample),
            &format!("{what}: the ignored seek"),
        );
        drop(s);
        // A seek for the second track moves it.
        let (player, state) = start();
        events_until(&player, |e| matches!(e, Event::TrackStarted { index: 1, .. }));
        wait_pos(&player, 1000);
        player.seek(1, 6000);
        finish(&player);
        let got = parts(&state, 0);
        assert_eq!(got.len(), 2, "{what}");
        let before = from_bytes(&got[0], sample);
        let all_a = [&a[..], &b[..]].concat();
        assert_same(
            &all_a[..before.len()],
            &before,
            &format!("{what}: until the seek in the second"),
        );
        assert_same(
            &b[6000 * CH..],
            &from_bytes(&got[1], sample),
            &format!("{what}: the second from its frame"),
        );
        let _: Arc<Mutex<FakeState>> = state;
    }
}

/// The same on a real ALSA device (the private one that writes to a file): after the discard the
/// stream is ready again and goes on taking sound, with no error and no loss at the end.
#[test]
fn the_stream_of_an_alsa_device_stays_open_after_a_seek() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let values = pattern(16, CH as u32, 400_000, 7);
    let path = make(dir.path(), "wav", 16, 44100, &values, "alsa");
    let (device, outs) = numbered(1);
    let player = Player::start(Box::new(device), vec![path]);
    events_until(&player, |e| matches!(e, Event::TrackStarted { .. }));
    player.pause();
    let mut seen = events_until(&player, |e| *e == Event::Paused);
    player.seek(0, 300_000);
    std::thread::sleep(Duration::from_millis(100));
    player.resume();
    seen.extend(finish(&player));
    assert_eq!(seen.last(), Some(&Event::Ended(EndReason::QueueDone)), "{seen:?}");
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, Event::TrackFailed { .. } | Event::Underrun { .. })),
        "{seen:?}"
    );
    let got = from_bytes(&std::fs::read(&outs[0]).unwrap(), Sample::S16);
    let tail = &values[300_000 * CH..];
    assert_same(tail, &got[got.len() - tail.len()..], "the end of the file device");
    assert!(
        got.len() < values.len() + tail.len(),
        "something was written before the seek"
    );
}

/// A track started at a time: the place is part of the start, so nothing of the file before it is
/// ever written (the one discard, before the first byte, finds the device empty).
#[test]
fn a_track_started_at_a_time_writes_nothing_before_it() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for (name, bits, rate) in [
        ("flac", 24, 96000),
        ("wav", 16, 44100),
        ("wv", 16, 44100),
        ("aiff", 24, 96000),
    ] {
        let values = pattern(bits, CH as u32, 24000, 61);
        let path = make(dir.path(), name, bits, rate, &values, "t");
        let other = make(dir.path(), name, bits, rate, &values[..4000], "u");
        for frame in [9000u64, 0, 23999] {
            let fake = slow();
            let state = fake.state.clone();
            let ns = frame * 1_000_000_000 / rate as u64;
            let player = Player::start_from(
                Box::new(fake),
                vec![path.clone(), other.clone()],
                Options::default(),
                Some((0, ns)),
                || {},
            );
            let events = finish(&player);
            assert_eq!(
                events.last(),
                Some(&Event::Ended(EndReason::QueueDone)),
                "{events:?}"
            );
            let s = state.lock().unwrap();
            assert_eq!(s.marks, vec![0], "{name}: nothing was written before the place");
            let sample = sample_for(bits);
            let got = from_bytes(&s.received[0], sample);
            let want = [&values[frame as usize * CH..], &values[..4000]].concat();
            assert_same(
                &want,
                &got,
                &format!("{name} from frame {frame}, then the next track whole"),
            );
        }
        // a place past the end ends the track as its end does: the next one plays whole
        let fake = slow();
        let state = fake.state.clone();
        let player = Player::start_from(
            Box::new(fake),
            vec![path.clone(), other.clone()],
            Options::default(),
            Some((0, 60_000_000_000)),
            || {},
        );
        let events = finish(&player);
        assert!(events.contains(&Event::TrackFinished { index: 0 }), "{events:?}");
        assert_eq!(
            events.last(),
            Some(&Event::Ended(EndReason::QueueDone)),
            "{events:?}"
        );
        let got = from_bytes(&state.lock().unwrap().received[0], sample_for(bits));
        assert_same(
            &values[..4000],
            &got,
            &format!("{name}: past the end, only the next track"),
        );
    }
}
