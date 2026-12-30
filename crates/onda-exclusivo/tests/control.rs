mod common;
use common::*;
use onda_exclusivo::*;
use std::time::{Duration, Instant};

fn wait_for(player: &Player, want: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut seen = Vec::new();
    loop {
        let e = player
            .events()
            .recv_timeout(Duration::from_secs(30))
            .expect("no event");
        let hit = want(&e);
        seen.push(e);
        if hit {
            return seen;
        }
    }
}

fn slow_fake() -> Fake {
    let mut fake = Fake::new(caps(&[Sample::S16], &[44100], &[2]));
    fake.max_frames = 1000;
    fake.write_delay = Duration::from_millis(10);
    fake
}

fn long_file(dir: &std::path::Path) -> (std::path::PathBuf, Vec<i32>) {
    let values = pattern(16, 2, 60000, 21);
    let p = dir.join("long.wav");
    write_wav(&p, &values, 16, 44100, 2);
    (p, values)
}

#[test]
fn pause_holds_the_writing_and_resume_continues_without_loss() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let (path, values) = long_file(dir.path());
    let fake = slow_fake();
    let state = fake.state.clone();
    let player = Player::start(Box::new(fake), vec![path]);
    wait_for(&player, |e| matches!(e, Event::TrackStarted { .. }));
    let start = Instant::now();
    while player.position().frames == 0 && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    player.pause();
    wait_for(&player, |e| *e == Event::Paused);
    let held = state.lock().unwrap().frames;
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        state.lock().unwrap().frames,
        held,
        "nothing is written while paused"
    );
    assert!(held < values.len() as u64 / 2, "it paused before the end");
    player.resume();
    wait_for(&player, |e| *e == Event::Resumed);
    let rest = wait_for(&player, |e| matches!(e, Event::Ended(_)));
    assert_eq!(rest.last(), Some(&Event::Ended(EndReason::QueueDone)));
    let s = state.lock().unwrap();
    assert_eq!(s.pauses, vec![true, false]);
    assert_same(
        &values,
        &from_bytes(&s.received[0], Sample::S16),
        "across a pause",
    );
    let pos = player.position();
    assert_eq!((pos.index, pos.frames, pos.rate), (0, 60000, 44100));
}

#[test]
fn the_position_moves_forward_and_stop_throws_away_what_is_left() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let (path, values) = long_file(dir.path());
    let fake = slow_fake();
    let state = fake.state.clone();
    let player = Player::start(Box::new(fake), vec![path]);
    wait_for(&player, |e| matches!(e, Event::TrackStarted { .. }));
    let mut last = 0;
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(50));
        let p = player.position();
        assert!(p.frames >= last && p.rate == 44100 && p.index == 0);
        last = p.frames;
    }
    assert!(last > 0, "the position moved");
    player.stop();
    let end = wait_for(&player, |e| matches!(e, Event::Ended(_)));
    assert_eq!(end.last(), Some(&Event::Ended(EndReason::Stopped)));
    let s = state.lock().unwrap();
    assert_eq!(s.discarded, 1);
    assert_eq!(s.drained, 0);
    let got = from_bytes(&s.received[0], Sample::S16);
    assert!(got.len() < values.len());
    assert_same(&values[..got.len()], &got, "what was written before the stop");
}

#[test]
fn a_device_that_goes_away_is_a_value_not_a_fall() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let (path, values) = long_file(dir.path());
    let other = dir.path().join("other.wav");
    write_wav(&other, &values[..2000], 16, 44100, 2);
    let mut fake = Fake::new(caps(&[Sample::S16], &[44100], &[2]));
    fake.max_frames = 1000;
    fake.gone_after = Some(5000);
    let state = fake.state.clone();
    let player = Player::start(Box::new(fake), vec![path, other]);
    match finish(&player).last() {
        Some(Event::Ended(EndReason::DeviceLost { error })) => {
            let at = player.position();
            assert_eq!((at.index, at.frames), (0, 5000));
            assert_eq!(error.kind, DeviceErrorKind::Gone);
        }
        other => panic!("{other:?}"),
    }
    let s = state.lock().unwrap();
    assert_eq!(s.received[0].len(), 5000 * 4);
    assert_same(
        &values[..10000],
        &from_bytes(&s.received[0], Sample::S16),
        "before the device went",
    );
}

#[test]
fn a_file_that_cannot_be_decoded_is_told_and_skipped() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.flac");
    std::fs::write(&bad, b"this is not sound at all").unwrap();
    let (good, values) = long_file(dir.path());
    let fake = Fake::new(caps(&[Sample::S16], &[44100], &[2]));
    let state = fake.state.clone();
    let events = play(fake, &[bad, good]);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::TrackFailed { index: 0, .. })),
        "{events:?}"
    );
    assert_same(
        &values,
        &from_bytes(&state.lock().unwrap().received[0], Sample::S16),
        "the next track",
    );
}

#[test]
fn a_new_order_for_what_follows_is_taken_with_the_device_open_and_a_late_one_is_refused() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let (a, va) = long_file(dir.path());
    let short = |name: &str, seed| {
        let values = pattern(16, 2, 5000, seed);
        let p = dir.path().join(name);
        write_wav(&p, &values, 16, 44100, 2);
        (p, values)
    };
    let (b, vb) = short("b.wav", 22);
    let (c, vc) = short("c.wav", 23);
    let fake = slow_fake();
    let state = fake.state.clone();
    let player = Player::start(Box::new(fake), vec![a, b.clone()]);
    wait_for(&player, |e| matches!(e, Event::TrackStarted { index: 0, .. }));
    wait_pos(&player, 1);
    assert!(
        !player.follow_with(1, vec![c.clone()]),
        "not for a track the thread has not taken"
    );
    assert!(
        player.follow_with(0, vec![c, b]),
        "taken while the first track plays"
    );
    let rest = wait_for(&player, |e| matches!(e, Event::Ended(_)));
    assert_eq!(rest.last(), Some(&Event::Ended(EndReason::QueueDone)));
    let started: Vec<usize> = rest
        .iter()
        .filter_map(|e| match e {
            Event::TrackStarted { index, .. } => Some(*index),
            _ => None,
        })
        .collect();
    assert_eq!(started, vec![1, 2]);
    let s = state.lock().unwrap();
    assert_eq!(s.received.len(), 1, "the device was never closed in between");
    let all: Vec<i32> = va.iter().chain(vc.iter()).chain(vb.iter()).copied().collect();
    assert_same(
        &all,
        &from_bytes(&s.received[0], Sample::S16),
        "the first track, then the new order",
    );
}

/// All of a track is written and the thread has not taken the next one yet: a new order still holds,
/// with the device open. The thread is held at that point by the call it makes after it says the
/// track is over.
#[test]
fn a_new_order_is_taken_between_the_end_of_a_track_and_the_start_of_the_next() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let songs: Vec<Vec<i32>> = (0..3).map(|n| pattern(16, 2, 3000, 70 + n)).collect();
    let paths: Vec<std::path::PathBuf> = (0..3).map(|n| dir.path().join(format!("{n}.wav"))).collect();
    for (path, song) in paths.iter().zip(&songs) {
        write_wav(path, song, 16, 44100, 2);
    }
    let fake = Fake::new(caps(&[Sample::S16], &[44100], &[2]));
    let state = fake.state.clone();
    let (go_on, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new((0, held));
    let player = Player::start_notified(
        Box::new(fake),
        vec![paths[0].clone(), paths[1].clone()],
        Options::default(),
        move || {
            let mut held = held.lock().unwrap();
            held.0 += 1;
            // the first call is for the start of the track, the second for its end
            if held.0 == 2 {
                let _ = held.1.recv_timeout(std::time::Duration::from_secs(20));
            }
        },
    );
    events_until(&player, |e| *e == Event::TrackFinished { index: 0 });
    let taken = player.follow_with(0, vec![paths[2].clone()]);
    let sought = player.seek(0, 10);
    go_on.send(()).unwrap();
    assert!(taken, "the order was refused");
    assert_eq!(sought, Sought::AllWritten);
    finish(&player);
    let got = from_bytes(&state.lock().unwrap().received[0], Sample::S16);
    assert_same(
        &[&songs[0][..], &songs[2]].concat(),
        &got,
        "the first, then the new second",
    );
}

/// What follows may be known the moment after the start, before the thread has taken its first track: it was taken, so
/// it plays. Many times, as nothing holds the thread there.
#[test]
fn a_new_order_handed_right_after_the_start_plays() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let songs: Vec<Vec<i32>> = (0..3).map(|n| pattern(16, 2, 2000, 80 + n)).collect();
    let paths: Vec<std::path::PathBuf> = (0..3).map(|n| dir.path().join(format!("{n}.wav"))).collect();
    for (path, song) in paths.iter().zip(&songs) {
        write_wav(path, song, 16, 44100, 2);
    }
    let whole: Vec<i32> = songs.concat();
    let mut handed = 0;
    let lost: Vec<usize> = (0..60)
        .filter(|_| {
            let fake = Fake::new(caps(&[Sample::S16], &[44100], &[2]));
            let state = fake.state.clone();
            let player = Player::start(Box::new(fake), vec![paths[0].clone()]);
            let taken = player.follow_with(0, paths[1..].to_vec());
            wait_for(&player, |e| matches!(e, Event::Ended(_)));
            let state = state.lock().unwrap();
            handed += usize::from(taken);
            taken && (state.received.len() != 1 || from_bytes(&state.received[0], Sample::S16) != whole)
        })
        .collect();
    assert!(handed > 0, "never taken: nothing was looked at");
    assert!(lost.is_empty(), "taken, and not played, in the rounds {lost:?}");
}
