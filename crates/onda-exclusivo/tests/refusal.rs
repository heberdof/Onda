mod common;
use common::*;
use onda_exclusivo::*;

fn refusal_of(events: &[Event]) -> Refusal {
    events
        .iter()
        .find_map(|e| match e {
            Event::Refused { refusal, .. } => Some(refusal.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no refusal in {events:?}"))
}

/// What the device does not accept is not played: the answer has what the file has and what the
/// device accepts, and nothing reached the device.
#[test]
fn a_rate_a_size_and_a_channel_count_the_device_lacks_are_refused() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let device = caps(&[Sample::S16, Sample::S24], &[44100, 48000], &[2]);
    // (bits, rate, channels, the reason)
    let cases = [
        (16, 96000, 2, RefusalReason::Rate),
        (32, 48000, 2, RefusalReason::Sample),
        (16, 48000, 6, RefusalReason::Channels),
        (24, 48000, 3, RefusalReason::Channels),
    ];
    for (bits, rate, ch, reason) in cases {
        let path = dir.path().join("a.wav");
        write_wav(&path, &pattern(bits, ch, 2000, 3), bits, rate, ch);
        let fake = Fake::new(device.clone());
        let state = fake.state.clone();
        let events = play(fake, &[path]);
        let r = refusal_of(&events);
        assert_eq!(r.reason, reason);
        assert_eq!(r.file.rate, rate);
        assert_eq!(r.file.channels, ch);
        assert_eq!(r.file.sample, sample_for(bits));
        assert_eq!(r.device, device, "the answer says what the device accepts");
        let s = state.lock().unwrap();
        assert!(
            s.opens.is_empty() && s.frames == 0,
            "nothing was opened or written: {:?}",
            s.opens
        );
        assert!(!events.iter().any(|e| matches!(e, Event::TrackStarted { .. })));
    }
}

/// A refused track in the middle of a queue is skipped; the others play untouched.
#[test]
fn a_refused_track_is_skipped_and_the_rest_plays_unchanged() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = (
        dir.path().join("a.wav"),
        dir.path().join("b.wav"),
        dir.path().join("c.wav"),
    );
    let (va, vc) = (pattern(16, 2, 3000, 1), pattern(16, 2, 3000, 2));
    write_wav(&a, &va, 16, 44100, 2);
    write_wav(&b, &pattern(16, 2, 3000, 9), 16, 96000, 2);
    write_wav(&c, &vc, 16, 44100, 2);
    let fake = Fake::new(caps(&[Sample::S16], &[44100], &[1, 2]));
    let state = fake.state.clone();
    let events = play(fake, &[a, b, c]);
    assert_eq!(refusal_of(&events).file.rate, 96000);
    let s = state.lock().unwrap();
    let expected: Vec<i32> = va.iter().chain(&vc).copied().collect();
    assert_same(
        &expected,
        &from_bytes(&s.received.concat(), Sample::S16),
        "around a refusal",
    );
}

/// A float file on a device with no integer format is refused too (nothing is converted).
#[test]
fn a_device_with_no_integer_format_refuses_a_float_file() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f.wav");
    write_wav_float(&path, &[0.5, -0.5, 0.25, 0.0], 44100, 2);
    let events = play(Fake::new(caps(&[], &[44100], &[2])), &[path]);
    assert_eq!(refusal_of(&events).reason, RefusalReason::Sample);
}
