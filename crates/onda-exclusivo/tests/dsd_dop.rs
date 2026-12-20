mod common;
mod dsdfiles;
use common::*;
use dsdfiles::{bits, joined, padded, undop, write_any};
use onda_exclusivo::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const DSD64: u32 = 2822400;
const DSD128: u32 = 5644800;
static BITS: AtomicU64 = AtomicU64::new(0);
static DIFF: AtomicU64 = AtomicU64::new(0);

fn same(want: &[Vec<u8>], got: &[Vec<u8>], what: &str) {
    let (n, d) = dsdfiles::compare(want, got);
    BITS.fetch_add(n, Ordering::SeqCst);
    DIFF.fetch_add(d, Ordering::SeqCst);
    assert_eq!(d, 0, "{what}: {d} of {n} bits differ");
}

/// A device that takes PCM only, in the sample formats given.
fn pcm_device(samples: &[Sample]) -> Fake {
    Fake::new(caps(samples, &[44100, 48000, 88200, 176400, 352800], &[1, 2]))
}

fn play_dop(output: impl Output + 'static, files: &[std::path::PathBuf]) -> Vec<Event> {
    let player = Player::start_with(Box::new(output), files.to_vec(), Options { dop: true });
    let mut events = Vec::new();
    loop {
        let e = player
            .events()
            .recv_timeout(Duration::from_secs(60))
            .expect("the player went silent");
        let end = matches!(e, Event::Ended(_));
        events.push(e);
        if end {
            return events;
        }
    }
}

fn started(events: &[Event]) -> Vec<(DeviceFormat, Agreement)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::TrackStarted {
                device, agreement, ..
            } => Some((*device, *agreement)),
            _ => None,
        })
        .collect()
}

/// DoP, when the caller says the device takes it: opened with exactly a 24-bit format at the PCM
/// rate that carries the DSD rate (DSD64 over 16 is 176400, DSD128 is 352800), the markers
/// alternate from the first frame, and the bits taken back out of the frames are those of the file.
#[test]
fn dop_gets_every_bit_with_the_markers_alternating() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    // (the sample the device offers, bytes of the sample, are the 24 bits in the high part)
    let samples = [
        (Sample::S24, 3, false),
        (Sample::S24In32, 4, false),
        (Sample::S32, 4, true),
    ];
    let mut runs = 0;
    for (sample, width, high) in samples {
        for ext in ["dsf", "dff"] {
            for channels in [1usize, 2] {
                for (dsd, rate) in [(DSD64, 176400), (DSD128, 352800)] {
                    // An odd number of bytes: the last frame is filled up with DSD silence.
                    let sound = bits(channels, 9427, 21 + dsd as u64);
                    let path = dir.path().join(format!("t.{ext}"));
                    write_any(&path, &sound, dsd);
                    let fake = pcm_device(&[Sample::S16, sample]);
                    let state = fake.state.clone();
                    // Short writes: the markers must go on across the pieces.
                    let fake = Fake {
                        max_frames: 37,
                        ..fake
                    };
                    let events = play_dop(fake, &[path]);
                    let what = format!("{sample:?} {ext} {channels}ch DSD at {dsd}");
                    let s = started(&events);
                    assert_eq!(s.len(), 1, "{what}: {events:?}");
                    let want = DeviceFormat {
                        sample,
                        rate,
                        channels: channels as u32,
                    };
                    assert_eq!(s[0].0, want, "{what}");
                    assert_eq!(s[0].1.dsd, Some(DsdMode::Dop), "{what}");
                    let st = state.lock().unwrap();
                    assert_eq!(st.opens, vec![want]);
                    let (got, next) = undop(&st.received[0], channels, width, high, 0x05);
                    same(&padded(&sound, 2), &got, &what);
                    let frames = got[0].len() / 2;
                    assert_eq!(next, if frames % 2 == 0 { 0x05 } else { 0xFA });
                    runs += 1;
                }
            }
        }
    }
    eprintln!(
        "COUNTS dsd_dop: {runs} runs, compared {} bits, {} differ",
        BITS.load(Ordering::SeqCst),
        DIFF.load(Ordering::SeqCst)
    );
}

/// DoP never without the caller's word, and never on a device that would cut the 24 bits.
#[test]
fn dop_is_used_only_when_allowed_and_only_on_24_bits_that_are_kept() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let sound = bits(2, 5000, 3);
    let path = dir.path().join("t.dsf");
    write_any(&path, &sound, DSD64);
    let refused = |events: &[Event]| {
        events
            .iter()
            .any(|e| matches!(e, Event::Refused { refusal, .. } if refusal.reason == RefusalReason::Dsd))
    };
    // Not allowed: refused, nothing opened, though a 24-bit device at the rate exists.
    let fake = pcm_device(&[Sample::S24, Sample::S32]);
    let state = fake.state.clone();
    let events = play(fake, &[path.clone()]);
    assert!(refused(&events), "{events:?}");
    assert!(state.lock().unwrap().opens.is_empty());
    // Allowed, but the device has only 16 bits: DoP would cut the sample, so refused.
    let fake = pcm_device(&[Sample::S16]);
    let state = fake.state.clone();
    let events = play_dop(fake, &[path.clone()]);
    assert!(refused(&events), "{events:?}");
    assert!(state.lock().unwrap().opens.is_empty());
    // Allowed, 24 bits, but not at 176400: refused.
    let fake = Fake::new(caps(&[Sample::S24], &[44100, 48000, 96000, 192000], &[2]));
    let events = play_dop(fake, &[path.clone()]);
    assert!(refused(&events), "{events:?}");
    // Allowed, 24 bits at the rate, but not the channels of the file: refused.
    let fake = Fake::new(caps(&[Sample::S24], &[176400], &[1]));
    let events = play_dop(fake, &[path]);
    assert!(refused(&events), "{events:?}");
}

/// The markers go on alternating across the joint of two tracks: one open device, one unbroken
/// run of frames, and the bits of both tracks one after the other, none lost, inserted or repeated.
#[test]
fn dop_markers_alternate_across_the_joint_of_two_tracks() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    // The first track has an odd number of bytes: its last byte waits for the first of the next.
    let a = bits(2, 9427, 31);
    let b = bits(2, 6001, 32);
    let pa = dir.path().join("a.dsf");
    let pb = dir.path().join("b.dff");
    write_any(&pa, &a, DSD64);
    write_any(&pb, &b, DSD64);
    let fake = pcm_device(&[Sample::S24]);
    let state = fake.state.clone();
    let events = play_dop(
        Fake {
            max_frames: 101,
            ..fake
        },
        &[pa, pb],
    );
    assert_eq!(started(&events).len(), 2, "{events:?}");
    let st = state.lock().unwrap();
    assert_eq!(st.opens.len(), 1, "the device stays open across the joint");
    assert_eq!(st.drained, 1);
    let (got, _) = undop(&st.received[0], 2, 3, false, 0x05);
    same(&padded(&joined(&a, &b), 2), &got, "dop joint");
}

/// The same joint for the layouts that group bytes: the bytes that do not fill a word wait.
#[test]
fn native_words_go_on_across_the_joint_of_two_tracks() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for (layout, word, little, rate) in [
        (DsdLayout::U32Be, 4, false, 88200),
        (DsdLayout::U32Le, 4, true, 88200),
        (DsdLayout::U16Le, 2, true, 176400),
        (DsdLayout::U8, 1, false, 352800),
    ] {
        let a = bits(2, 9427, 41);
        let b = bits(2, 4099, 42);
        let c = bits(2, 3, 43);
        let paths: Vec<_> = [("a.dsf", &a), ("b.dff", &b), ("c.dsf", &c)]
            .iter()
            .map(|(n, s)| {
                let p = dir.path().join(n);
                write_any(&p, s, DSD64);
                p
            })
            .collect();
        let mut c1 = caps(&[Sample::S24], &[rate], &[2]);
        c1.dsd = vec![layout];
        let fake = Fake {
            max_frames: 53,
            ..Fake::new(c1)
        };
        let state = fake.state.clone();
        let events = play(fake, &paths);
        assert_eq!(started(&events).len(), 3, "{events:?}");
        let st = state.lock().unwrap();
        assert_eq!(st.opens.len(), 1, "{layout:?}: the device stays open");
        assert_eq!(st.drained, 1, "{layout:?}: drained once, at the end");
        let got = dsdfiles::unregroup(&st.received[0], 2, word, little);
        same(
            &padded(&joined(&joined(&a, &b), &c), word),
            &got,
            &format!("joint {layout:?}"),
        );
    }
}

/// A change of format reopens the device: the end of the first track is written (filled up
/// with silence) and drained before the new opening, and nothing of either end is lost. This
/// holds for two DSD rates, DSD after PCM and PCM after DSD.
#[test]
fn a_change_of_format_drains_closes_and_opens_again() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let a = bits(2, 9427, 51); // DSD64
    let b = bits(2, 9001, 52); // DSD128
    let c = bits(2, 7003, 53); // DSD128 again, as DoP does not apply: native
    let d = bits(1, 8001, 54); // one channel: another channel count
    let (pa, pb, pc, pd) = (
        dir.path().join("a.dsf"),
        dir.path().join("b.dff"),
        dir.path().join("c.dsf"),
        dir.path().join("d.dff"),
    );
    write_any(&pa, &a, DSD64);
    write_any(&pb, &b, DSD128);
    write_any(&pc, &c, DSD128);
    write_any(&pd, &d, DSD64);
    let pcm = dir.path().join("p.wav");
    let tone = pattern(16, 2, 3000, 8);
    write_wav(&pcm, &tone, 16, 44100, 2);

    let mut c1 = caps(
        &[Sample::S16, Sample::S24],
        &[44100, 88200, 176400, 352800],
        &[1, 2],
    );
    c1.dsd = vec![DsdLayout::U32Be];
    let fake = Fake::new(c1);
    let state = fake.state.clone();
    // DSD64, PCM, DSD128, DSD128, DSD64 mono, PCM
    let events = play(fake, &[pa, pcm.clone(), pb, pc, pd, pcm]);
    let s = started(&events);
    assert_eq!(s.len(), 6, "{events:?}");
    let st = state.lock().unwrap();
    let u32be = |rate, channels| DeviceFormat {
        sample: Sample::Dsd(DsdLayout::U32Be),
        rate,
        channels,
    };
    let pcm_fmt = DeviceFormat {
        sample: Sample::S16,
        rate: 44100,
        channels: 2,
    };
    assert_eq!(
        st.opens,
        vec![
            u32be(88200, 2),
            pcm_fmt,
            u32be(176400, 2),
            u32be(88200, 1),
            pcm_fmt
        ]
    );
    assert_eq!(st.drained, 5, "every opening is drained before the next");
    let dsd = |i: usize, ch: usize| dsdfiles::unregroup(&st.received[i], ch, 4, false);
    same(&padded(&a, 4), &dsd(0, 2), "dsd64 before pcm");
    assert_eq!(
        from_bytes(&st.received[1], Sample::S16),
        tone,
        "the PCM between is untouched"
    );
    same(&padded(&joined(&b, &c), 4), &dsd(2, 2), "dsd128 twice");
    same(&padded(&d, 4), &dsd(3, 1), "dsd64 mono");
    assert_eq!(from_bytes(&st.received[4], Sample::S16), tone);
}
