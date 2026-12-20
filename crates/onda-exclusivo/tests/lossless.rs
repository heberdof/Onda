mod common;
use common::*;
use onda_exclusivo::*;

const RATES: [u32; 5] = [44100, 48000, 96000, 192000, 384000];

fn make(
    dir: &std::path::Path,
    kind: &str,
    bits: u32,
    rate: u32,
    ch: u32,
    values: &[i32],
) -> std::path::PathBuf {
    let path = dir.join(format!("t.{kind}"));
    match kind {
        "wav" => write_wav(&path, values, bits, rate, ch),
        _ => encode(&path, values, bits, rate, ch, "flacenc"),
    }
    path
}

/// Files without loss, in every format of the matrix: the private device receives, sample by
/// sample, the values of the file.
#[test]
fn every_sample_reaches_the_device_with_its_value() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let mut files = 0;
    for kind in ["flac", "wav"] {
        for bits in [16, 24, 32] {
            for rate in RATES {
                for ch in [1, 2] {
                    let values = pattern(bits, ch, 9000, rate as u64 + bits as u64);
                    let path = make(dir.path(), kind, bits, rate, ch, &values);
                    let (device, outs) = numbered(1);
                    let events = play(device, &[path]);
                    let what = format!("{kind} {bits} bits {rate} Hz {ch} ch");
                    let started = events.iter().find_map(|e| match e {
                        Event::TrackStarted {
                            agreement, guarantee, ..
                        } => Some((*agreement, *guarantee)),
                        _ => None,
                    });
                    let (agreement, guarantee) = started.unwrap_or_else(|| panic!("{what}: {events:?}"));
                    assert_eq!(guarantee, Guarantee::BitPerfect, "{what}");
                    assert_eq!(agreement.device.rate, rate, "{what}");
                    assert_eq!(agreement.device.channels, ch, "{what}");
                    assert_eq!(
                        events.last(),
                        Some(&Event::Ended(EndReason::QueueDone)),
                        "{what}: {events:?}"
                    );
                    assert!(
                        !events.iter().any(|e| matches!(e, Event::Underrun { .. })),
                        "{what}"
                    );
                    // What the device received, read back at the size it was agreed at.
                    let got = from_bytes(&std::fs::read(&outs[0]).unwrap(), agreement.device.sample);
                    let shift = agreement.device.sample.bits() - bits;
                    let expected: Vec<i32> = values.iter().map(|v| v << shift).collect();
                    assert_same(&expected, &got, &what);
                    files += 1;
                }
            }
        }
    }
    eprintln!("FILES {files}");
    print_totals("lossless");
}

/// A device that only takes 32 bits and two channels: zeros fill the low bits and the mono file
/// goes equal on both; every value is still the file's value (shifted into place).
#[test]
fn zero_fill_and_mono_on_two_channels_keep_every_value() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for (bits, ch) in [(16, 1), (16, 2), (24, 1), (24, 2)] {
        let values = pattern(bits, ch, 5000, 77);
        let path = make(dir.path(), "flac", bits, 48000, ch, &values);
        let fake = Fake::new(caps(&[Sample::S32], &[48000], &[2]));
        let state = fake.state.clone();
        let events = play(fake, &[path]);
        let guarantee = events.iter().find_map(|e| match e {
            Event::TrackStarted { guarantee, .. } => Some(*guarantee),
            _ => None,
        });
        assert_eq!(
            guarantee,
            Some(Guarantee::BitPerfect),
            "zero padding keeps the promise: {events:?}"
        );
        let s = state.lock().unwrap();
        assert_eq!(s.opens[0].sample, Sample::S32);
        assert_eq!(s.opens[0].channels, 2);
        let got = from_bytes(&s.received[0], Sample::S32);
        let shift = 32 - bits;
        let expected: Vec<i32> = if ch == 1 {
            values.iter().flat_map(|v| [v << shift, v << shift]).collect()
        } else {
            values.iter().map(|v| v << shift).collect()
        };
        assert_same(
            &expected,
            &got,
            &format!("{bits} bits {ch} ch on a 32-bit stereo device"),
        );
        // The low bits are zeros, and shifting back gives the file's value.
        assert!(got.iter().all(|v| v.trailing_zeros() >= shift || *v == 0));
    }
    print_totals("zero fill");
}

/// A short write and a device that runs dry: every sample still arrives once, in order, and the
/// dry moment is told.
#[test]
fn short_writes_and_a_dry_device_lose_nothing_and_are_told() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let values = pattern(16, 2, 20000, 5);
    let path = make(dir.path(), "wav", 16, 44100, 2, &values);
    let mut fake = Fake::new(caps(&[Sample::S16], &[44100], &[2]));
    fake.max_frames = 7;
    fake.underrun_at_write = Some(100);
    let state = fake.state.clone();
    let events = play(fake, &[path]);
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::Underrun { .. }))
            .count(),
        1,
        "{events:?}"
    );
    let got = from_bytes(&state.lock().unwrap().received[0], Sample::S16);
    assert_same(&values, &got, "short writes");
    assert_eq!(state.lock().unwrap().drained, 1, "the end drains the device");
}

/// Nothing that changes sound is in the decoding chain.
#[test]
fn no_converter_resampler_or_volume_is_in_the_chain() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for kind in ["flac", "wav"] {
        let values = pattern(24, 2, 3000, 1);
        let path = make(dir.path(), kind, 24, 96000, 2, &values);
        let names = decoder_elements(&path).unwrap();
        assert!(!names.is_empty());
        for n in &names {
            for banned in [
                "convert",
                "resample",
                "volume",
                "plug",
                "level",
                "equalizer",
                "rgvolume",
                "alsasink",
            ] {
                assert!(!n.contains(banned), "{kind}: {n} is in the chain: {names:?}");
            }
        }
    }
}
