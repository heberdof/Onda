mod common;
mod dsdfiles;
use common::*;
use dsdfiles::{bits, padded, unregroup, write_any, write_dff};
use onda_exclusivo::*;
use std::sync::atomic::{AtomicU64, Ordering};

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

fn device(layouts: &[DsdLayout], rates: &[u32]) -> Fake {
    let mut c = caps(&[Sample::S16, Sample::S24, Sample::S32], rates, &[1, 2]);
    c.dsd = layouts.to_vec();
    Fake::new(c)
}

fn started(events: &[Event]) -> Vec<(FileFormat, DeviceFormat, Agreement, Guarantee)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::TrackStarted {
                file,
                device,
                agreement,
                guarantee,
                ..
            } => Some((*file, *device, *agreement, *guarantee)),
            _ => None,
        })
        .collect()
}

/// Each layout the device can declare: the device is opened with exactly that layout at exactly
/// the rate the layout needs (written down here, not computed by the crate: a frame is one word
/// of each channel, so the rate is the DSD rate over the bits of the word), and what it receives,
/// taken back out of its words, is every bit of the file.
#[test]
fn every_native_layout_is_opened_at_its_rate_and_gets_every_bit() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    // (layout, bytes per word, little endian, rate for DSD64, rate for DSD128)
    let layouts = [
        (DsdLayout::U8, 1, false, 352800, 705600),
        (DsdLayout::U16Le, 2, true, 176400, 352800),
        (DsdLayout::U16Be, 2, false, 176400, 352800),
        (DsdLayout::U32Le, 4, true, 88200, 176400),
        (DsdLayout::U32Be, 4, false, 88200, 176400),
    ];
    let mut runs = 0;
    for (layout, word, little, r64, r128) in layouts {
        for ext in ["dsf", "dff"] {
            for channels in [1usize, 2] {
                for (dsd, rate) in [(DSD64, r64), (DSD128, r128)] {
                    let sound = bits(channels, 9427, (dsd + word as u32) as u64);
                    let path = dir.path().join(format!("t.{ext}"));
                    write_any(&path, &sound, dsd);
                    // The device takes this layout only, and the rates of every PCM and of DSD.
                    let fake = device(&[layout], &[44100, 88200, 176400, 352800, 705600]);
                    let state = fake.state.clone();
                    let events = play(fake, &[path]);
                    let what = format!("{layout:?} {ext} {channels}ch DSD at {dsd}");
                    let s = started(&events);
                    assert_eq!(s.len(), 1, "{what}: {events:?}");
                    let (file, dev, agreement, guarantee) = s[0];
                    assert_eq!((file.sample, file.rate), (Sample::Dsd1, dsd), "{what}");
                    assert_eq!(
                        dev,
                        DeviceFormat {
                            sample: Sample::Dsd(layout),
                            rate,
                            channels: channels as u32
                        },
                        "{what}"
                    );
                    assert_eq!(agreement.dsd, Some(DsdMode::Native(layout)), "{what}");
                    assert_eq!(guarantee, Guarantee::BitPerfect);
                    let st = state.lock().unwrap();
                    assert_eq!(st.opens, vec![dev], "{what}: the device is opened once, so");
                    let got = unregroup(&st.received[0], channels, word, little);
                    same(&padded(&sound, word), &got, &what);
                    runs += 1;
                }
            }
        }
    }
    eprintln!(
        "COUNTS dsd_native layouts: {runs} runs, compared {} bits, {} differ",
        BITS.load(Ordering::SeqCst),
        DIFF.load(Ordering::SeqCst)
    );
}

/// With several layouts declared, the widest word whose rate the device has is the one used.
#[test]
fn the_layout_is_the_widest_one_whose_rate_the_device_has() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let sound = bits(2, 5000, 9);
    let path = dir.path().join("t.dff");
    write_dff(&path, &sound, DSD64, false);
    let all = DsdLayout::PREFERRED;
    let used = |layouts: &[DsdLayout], rates: &[u32]| {
        let events = play(device(layouts, rates), &[path.clone()]);
        started(&events).first().map(|s| s.1)
    };
    let fmt = |l, rate| {
        Some(DeviceFormat {
            sample: Sample::Dsd(l),
            rate,
            channels: 2,
        })
    };
    assert_eq!(used(&all, &[88200, 176400, 352800]), fmt(DsdLayout::U32Be, 88200));
    assert_eq!(
        used(&all[1..], &[88200, 176400, 352800]),
        fmt(DsdLayout::U32Le, 88200)
    );
    // The wide layouts are declared but the device lacks their rate: the next one is used.
    assert_eq!(used(&all, &[176400, 352800]), fmt(DsdLayout::U16Be, 176400));
    assert_eq!(used(&all, &[352800]), fmt(DsdLayout::U8, 352800));
    // Native is used even when DoP would be possible too.
    assert_eq!(
        used(&[DsdLayout::U8], &[176400, 352800]),
        fmt(DsdLayout::U8, 352800)
    );
    // No rate of any declared layout: refused, and DSD64's PCM neighbours are not enough.
    assert_eq!(used(&all, &[44100, 48000, 384000]), None);
}

/// The private ALSA device that writes to a file: the same bits, opened through ALSA's own
/// DSD formats; the file it writes holds the words of the layout it was opened with.
#[test]
fn the_alsa_file_device_receives_every_bit_natively() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let mut runs = 0;
    for ext in ["dsf", "dff"] {
        for channels in [1usize, 2] {
            for dsd in [DSD64, DSD128] {
                let sound = bits(channels, 9427, 11 + dsd as u64);
                let path = dir.path().join(format!("t.{ext}"));
                write_any(&path, &sound, dsd);
                let (out, files) = numbered(1);
                let events = play(out, &[path]);
                let s = started(&events);
                assert_eq!(s.len(), 1, "{events:?}");
                // The private device declares every layout: the widest word is used.
                let rate = dsd / 32;
                assert_eq!(
                    s[0].1,
                    DeviceFormat {
                        sample: Sample::Dsd(DsdLayout::U32Be),
                        rate,
                        channels: channels as u32
                    }
                );
                let raw = std::fs::read(&files[0]).unwrap();
                let got = unregroup(&raw, channels, 4, false);
                same(
                    &padded(&sound, 4),
                    &got,
                    &format!("alsa {ext} {channels}ch {dsd}"),
                );
                runs += 1;
            }
        }
    }
    eprintln!(
        "COUNTS dsd_native alsa: {runs} runs, compared {} bits, {} differ",
        BITS.load(Ordering::SeqCst),
        DIFF.load(Ordering::SeqCst)
    );
}
