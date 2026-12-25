mod common;
mod dsdfiles;
use common::*;
use dsdfiles::{bits, padded, undop, unregroup, write_any};
use onda_exclusivo::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const DSD64: u32 = 2822400;
static BITS: AtomicU64 = AtomicU64::new(0);
static DIFF: AtomicU64 = AtomicU64::new(0);

fn same(want: &[Vec<u8>], got: &[Vec<u8>], what: &str) {
    let (n, d) = dsdfiles::compare(want, got);
    BITS.fetch_add(n, Ordering::SeqCst);
    DIFF.fetch_add(d, Ordering::SeqCst);
    assert_eq!(d, 0, "{what}: {d} of {n} bits differ");
}

/// How the bits go to the device: natively in words of some layout, or as DoP in a sample size.
#[derive(Clone, Copy)]
struct Mode {
    name: &'static str,
    layout: Option<DsdLayout>,
    sample: Sample,
    /// Bytes of each channel one frame of the device holds.
    group: usize,
    /// Bytes of one device sample or word.
    word: usize,
    little: bool,
    high: bool,
}

const MODES: [Mode; 4] = [
    Mode {
        name: "native 8",
        layout: Some(DsdLayout::U8),
        sample: Sample::S16,
        group: 1,
        word: 1,
        little: false,
        high: false,
    },
    Mode {
        name: "native 16 le",
        layout: Some(DsdLayout::U16Le),
        sample: Sample::S16,
        group: 2,
        word: 2,
        little: true,
        high: false,
    },
    Mode {
        name: "native 32 be",
        layout: Some(DsdLayout::U32Be),
        sample: Sample::S16,
        group: 4,
        word: 4,
        little: false,
        high: false,
    },
    Mode {
        name: "DoP 24",
        layout: None,
        sample: Sample::S24,
        group: 2,
        word: 3,
        little: false,
        high: false,
    },
];
const DOP32: Mode = Mode {
    name: "DoP 32",
    layout: None,
    sample: Sample::S32,
    group: 2,
    word: 4,
    little: false,
    high: true,
};

fn device(mode: Mode, frames: usize) -> Fake {
    let mut c = caps(
        &[Sample::S16, mode.sample],
        &[44100, 88200, 176400, 352800, 705600],
        &[1, 2],
    );
    c.dsd = mode.layout.into_iter().collect();
    let mut fake = Fake::new(c);
    // About forty writes for the whole track, so that a test can act in the middle.
    fake.max_frames = (frames / 40).max(1);
    fake.write_delay = Duration::from_millis(3);
    fake
}

/// The channels' bytes of everything one opening received; for DoP this also fails if the markers
/// stop alternating anywhere, across a seek too.
fn decode(received: &[u8], ch: usize, mode: Mode) -> Vec<Vec<u8>> {
    if mode.layout.is_some() {
        unregroup(received, ch, mode.word, mode.little)
    } else {
        undop(received, ch, mode.word, mode.high, 0x05).0
    }
}

fn check(sound: &[Vec<u8>], mode: Mode, what: &str, state: &std::sync::Mutex<FakeState>, targets: &[u64]) {
    let ch = sound.len();
    let (received, marks) = {
        let s = state.lock().unwrap();
        (s.received[0].clone(), s.marks.clone())
    };
    let got = decode(&received, ch, mode);
    let want = padded(sound, mode.group);
    let frame_bytes = mode.word * ch;
    let total = got[0].len();
    let mut cuts = vec![0];
    cuts.extend(marks.iter().map(|m| m / frame_bytes * mode.group));
    cuts.push(total);
    for (k, w) in cuts.windows(2).enumerate() {
        let len = w[1] - w[0];
        let part: Vec<Vec<u8>> = got.iter().map(|c| c[w[0]..w[1]].to_vec()).collect();
        let last = k == cuts.len() - 2;
        let from = |t: u64| (t as usize * mode.group).min(want[0].len());
        let slice = |t: u64| -> Vec<Vec<u8>> {
            want.iter()
                .map(|c| c[from(t)..(from(t) + len).min(c.len())].to_vec())
                .collect()
        };
        if k == 0 {
            same(&slice(0), &part, &format!("{what}: before the seek"));
            continue;
        }
        let t = targets
            .iter()
            .filter(|t| !last || **t == *targets.last().unwrap())
            .find(|t| slice(**t) == part)
            .unwrap_or_else(|| {
                panic!("{what}: part {k} ({len} bytes) is not the file from any frame asked {targets:?}")
            });
        same(&slice(*t), &part, &format!("{what}: part {k} from frame {t}"));
        if last {
            assert_eq!(
                from(*t) + len,
                want[0].len(),
                "{what}: the last part reaches the end"
            );
        }
    }
}

fn one(ext: &str, ch: usize, mode: Mode, dir: &std::path::Path) {
    let sound = bits(ch, 8003, 40 + ch as u64 + mode.word as u64);
    let path = dir.join(format!("t.{ext}"));
    write_any(&path, &sound, DSD64);
    let total = sound[0].len().div_ceil(mode.group) as u64;
    let whole = (sound[0].len() / mode.group) as u64;
    let name = format!("{} {ext} {ch}ch", mode.name);
    let run = |scenario: &str, act: &dyn Fn(&Player, &std::sync::Mutex<FakeState>), targets: &[u64]| {
        let fake = device(mode, total as usize);
        let state = fake.state.clone();
        let player = Player::start_with(
            Box::new(fake),
            vec![path.clone()],
            Options {
                dop: mode.layout.is_none(),
            },
        );
        act(&player, &state);
        let events = finish(&player);
        let what = format!("{name}, {scenario}");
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
        check(&sound, mode, &what, &state, targets);
        assert_eq!(
            state.lock().unwrap().opens.len(),
            1,
            "{what}: the stream stayed open"
        );
        events
    };
    let seek = |p: &Player, at: u64| {
        p.seek(0, at);
        let now = p.position().frames;
        assert!(
            now >= at && now <= at + total / 8 + 2,
            "the position follows at once: {now} for {at}"
        );
    };
    run(
        "forward",
        &|p, _| {
            wait_pos(p, total / 10);
            seek(p, total * 6 / 10)
        },
        &[total * 6 / 10],
    );
    run(
        "backward",
        &|p, _| {
            wait_pos(p, total * 7 / 10);
            seek(p, total / 20 + 1)
        },
        &[total / 20 + 1],
    );
    run(
        "to the start",
        &|p, _| {
            wait_pos(p, total / 3);
            seek(p, 0)
        },
        &[0],
    );
    run(
        "the last frames",
        &|p, _| {
            wait_pos(p, total / 10);
            seek(p, whole - 3)
        },
        &[whole - 3],
    );
    run(
        "a half frame at the end",
        &|p, _| {
            wait_pos(p, total / 10);
            p.seek(0, total - 1);
        },
        &[total - 1],
    );
    let events = run(
        "past the end",
        &|p, _| {
            wait_pos(p, total / 10);
            p.seek(0, total + 500);
        },
        &[total + 500],
    );
    assert!(
        events.contains(&Event::TrackFinished { index: 0 }),
        "{name}: {events:?}"
    );
    let quick = [total / 8, total * 3 / 4, 7, total * 5 / 8, total / 2 + 1];
    run(
        "several quickly",
        &|p, _| {
            wait_pos(p, total / 20);
            for t in quick {
                p.seek(0, t);
            }
        },
        &quick,
    );
    run(
        "while paused",
        &|p, state| {
            wait_pos(p, total / 5);
            p.pause();
            events_until(p, |e| *e == Event::Paused);
            let held = state.lock().unwrap().received[0].len();
            p.seek(0, total / 2);
            assert_eq!(p.position().frames, total / 2);
            std::thread::sleep(Duration::from_millis(120));
            {
                let s = state.lock().unwrap();
                assert_eq!(s.received[0].len(), held, "nothing is written while paused");
                assert_eq!(s.pauses, vec![true]);
            }
            p.resume();
        },
        &[total / 2],
    );
}

/// After a seek the device receives every bit of the file from that frame (a frame of the device:
/// the bytes of every channel that one device word holds), natively in every layout and as DoP in
/// both sample sizes, and in DoP the markers go on alternating across the seek.
#[test]
fn the_device_receives_the_bits_from_the_frame_asked_and_the_markers_do_not_break() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let mut runs = 0;
    for mode in MODES.iter().chain([&DOP32]) {
        for ext in ["dsf", "dff"] {
            for ch in [1, 2] {
                one(ext, ch, *mode, dir.path());
                runs += 1;
            }
        }
    }
    eprintln!(
        "COUNTS seek dsd: {runs} files, compared {} bits, {} differ",
        BITS.load(Ordering::SeqCst),
        DIFF.load(Ordering::SeqCst)
    );
}

/// A DSD track started at a place: the first bits the device gets are the file's from that frame
/// (natively and as DoP, with the markers starting right), and a place past the end ends the track.
#[test]
fn a_dsd_track_started_at_a_place_writes_the_bits_from_there() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for mode in [MODES[0], MODES[2], MODES[3], DOP32] {
        for ext in ["dsf", "dff"] {
            let sound = bits(2, 8003, 90 + mode.word as u64);
            let path = dir.path().join(format!("p.{ext}"));
            write_any(&path, &sound, DSD64);
            let want = padded(&sound, mode.group);
            let total = sound[0].len().div_ceil(mode.group) as u64;
            let rate = DSD64 as u64 / 8 / mode.group as u64;
            for (frame, ends) in [(total / 3, false), (0, false), (total + 400, true)] {
                let fake = device(mode, total as usize);
                let state = fake.state.clone();
                let player = Player::start_from(
                    Box::new(fake),
                    vec![path.clone()],
                    Options {
                        dop: mode.layout.is_none(),
                    },
                    Some((0, frame * 1_000_000_000 / rate)),
                    || {},
                );
                let events = finish(&player);
                let what = format!("{} {ext} from device frame {frame}", mode.name);
                assert_eq!(
                    events.last(),
                    Some(&Event::Ended(EndReason::QueueDone)),
                    "{what}: {events:?}"
                );
                let s = state.lock().unwrap();
                assert_eq!(s.marks, vec![0], "{what}: nothing before the place");
                let got = decode(&s.received[0], 2, mode);
                if ends {
                    assert!(got[0].is_empty(), "{what}");
                    assert!(events.contains(&Event::TrackFinished { index: 0 }));
                } else {
                    let from = frame as usize * mode.group;
                    let expect: Vec<Vec<u8>> = want.iter().map(|c| c[from..].to_vec()).collect();
                    same(&expect, &got, &what);
                }
            }
        }
    }
}
