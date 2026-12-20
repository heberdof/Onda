mod common;
use common::*;
use onda_exclusivo::*;

fn flac(dir: &std::path::Path, name: &str, v: &[i32], bits: u32, rate: u32, ch: u32) -> std::path::PathBuf {
    let p = dir.join(name);
    encode(&p, v, bits, rate, ch, "flacenc");
    p
}

fn assert_no_gap_event(events: &[Event]) {
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::Underrun { .. } | Event::TrackFailed { .. })),
        "{events:?}"
    );
    assert_eq!(
        events.last(),
        Some(&Event::Ended(EndReason::QueueDone)),
        "{events:?}"
    );
}

/// Two and three tracks of the same format in a row: one opening of the device (the private
/// configuration has a file for one opening only), and the file has the samples of one track and
/// then the next with none lost, inserted or repeated. The cuts fall in the middle of FLAC blocks.
#[test]
fn tracks_of_the_same_format_join_without_loss_or_insertion() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for (bits, rate, parts) in [(16, 44100, 2), (24, 96000, 3), (32, 48000, 3), (16, 44100, 2)] {
        let whole = pattern(bits, 2, 30000, bits as u64 * 7 + parts as u64);
        let cuts: Vec<usize> = if parts == 2 {
            vec![0, 2 * 12345, whole.len()]
        } else {
            vec![0, 2 * 4097, 2 * 15001, whole.len()]
        };
        let files: Vec<_> = cuts
            .windows(2)
            .enumerate()
            .map(|(i, w)| {
                flac(
                    dir.path(),
                    &format!("p{i}.flac"),
                    &whole[w[0]..w[1]],
                    bits,
                    rate,
                    2,
                )
            })
            .collect();
        let (device, outs) = numbered(1);
        let events = play(device, &files);
        assert_no_gap_event(&events);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, Event::TrackStarted { .. }))
                .count(),
            parts
        );
        let got = from_bytes(&std::fs::read(&outs[0]).unwrap(), device_sample(&events, 0));
        assert_same(&whole, &got, &format!("{parts} tracks of {bits} bits"));
    }
    print_totals("joint");
}

/// The same joint on the device of our own: it is opened once and drained once, at the very end.
#[test]
fn the_device_is_opened_once_and_drained_at_the_end() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let a = pattern(16, 2, 5000, 1);
    let b = pattern(16, 2, 7000, 2);
    let files = [
        flac(dir.path(), "a.flac", &a, 16, 44100, 2),
        flac(dir.path(), "b.flac", &b, 16, 44100, 2),
    ];
    let mut fake = Fake::new(caps(&[Sample::S16], &[44100], &[2]));
    fake.max_frames = 333;
    let state = fake.state.clone();
    assert_no_gap_event(&play(fake, &files));
    let s = state.lock().unwrap();
    assert_eq!((s.opens.len(), s.drained), (1, 1));
    let expected: Vec<i32> = a.iter().chain(&b).copied().collect();
    assert_same(
        &expected,
        &from_bytes(&s.received[0], Sample::S16),
        "joint with short writes",
    );
}

/// A change of rate: the device is drained, closed and opened again; every sample of the end of
/// the first and of the start of the second is there (one file per opening).
#[test]
fn a_change_of_rate_reopens_the_device_and_loses_nothing() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let a1 = pattern(16, 2, 20000, 11);
    let a2 = pattern(16, 2, 9000, 12);
    let b = pattern(24, 2, 25000, 13);
    let c = pattern(16, 2, 6000, 14);
    let files = [
        flac(dir.path(), "a1.flac", &a1, 16, 44100, 2),
        flac(dir.path(), "a2.flac", &a2, 16, 44100, 2),
        flac(dir.path(), "b.flac", &b, 24, 96000, 2),
        flac(dir.path(), "c.flac", &c, 16, 44100, 2),
    ];
    let (device, outs) = numbered(3);
    let events = play(device, &files);
    assert_no_gap_event(&events);
    let first: Vec<i32> = a1.iter().chain(&a2).copied().collect();
    assert_same(
        &first,
        &from_bytes(&std::fs::read(&outs[0]).unwrap(), Sample::S16),
        "before the change",
    );
    assert_same(
        &b,
        &from_bytes(&std::fs::read(&outs[1]).unwrap(), device_sample(&events, 2)),
        "after the change",
    );
    assert_same(
        &c,
        &from_bytes(&std::fs::read(&outs[2]).unwrap(), Sample::S16),
        "back again",
    );
    print_totals("rate change");

    // The order of the calls: drained before the next opening.
    let fake = Fake::new(caps(&[Sample::S16, Sample::S24In32], &[44100, 96000], &[2]));
    let state = fake.state.clone();
    assert_no_gap_event(&play(fake, &files[1..4].to_vec()));
    let s = state.lock().unwrap();
    assert_eq!(s.opens.len(), 3);
    assert_eq!(s.drained, 3, "each opening is drained before it is closed");
    assert_eq!(s.opens[1].rate, 96000);
}
