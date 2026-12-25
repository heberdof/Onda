//! A stretch of a file played as a track of its own: where it starts and ends, the joint between
//! stretches of the same file (one open stream, no sample lost or repeated, the cut on the exact
//! frame), and the position and the seek that count from the start of the stretch.
mod common;
use common::*;
use onda_exclusivo::*;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const FRAME_BYTES: usize = 4;

/// A file of `seconds` of a known pattern (16-bit stereo) at `rate`: the samples and the path.
fn disc(dir: &std::path::Path, rate: u32, seconds: u32, seed: u64) -> (PathBuf, Vec<i32>) {
    let values = pattern(16, 2, (rate * seconds) as usize, seed);
    let path = dir.join(format!("disc{rate}.wav"));
    write_wav(&path, &values, 16, rate, 2);
    (path, values)
}

fn device() -> Fake {
    Fake::new(caps(&[Sample::S16], &[11025, 22050, 32000, 44100, 48000], &[2]))
}

fn piece(path: &PathBuf, from: u64, to: Option<u64>) -> Piece {
    Piece {
        path: path.clone(),
        span: Some(Span { from, to }),
    }
}

/// The frames of the source that the stretch `from..to` is, at `rate`, as the values the device gets.
fn stretch(values: &[i32], rate: u32, from: u64, to: Option<u64>) -> Vec<i32> {
    let a = Span::frame_of(from, rate) as usize * 2;
    let b = to.map_or(values.len(), |to| Span::frame_of(to, rate) as usize * 2);
    values[a..b].to_vec()
}

fn run(device: &Fake, pieces: Vec<Piece>, from: Option<(usize, u64)>) -> Vec<Event> {
    let player = Player::start_guarded(
        Box::new(device.clone()),
        pieces,
        Options::default(),
        from,
        false,
        || {},
    );
    let mut events = Vec::new();
    loop {
        let event = player
            .events()
            .recv_timeout(Duration::from_secs(60))
            .expect("the player went silent");
        let end = matches!(event, Event::Ended(_));
        events.push(event);
        if end {
            return events;
        }
    }
}

fn received(device: &Fake, opening: usize) -> Vec<i32> {
    from_bytes(&device.state.lock().unwrap().received[opening], Sample::S16)
}

fn started(events: &[Event]) -> Vec<usize> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::TrackStarted { index, .. } => Some(*index),
            _ => None,
        })
        .collect()
}

#[test]
fn the_units_of_a_sheet_fall_on_the_nearest_frame() {
    assert_eq!(Span::frame_of(1, 44100), 588);
    assert_eq!(Span::frame_of(75, 44100), 44100);
    assert_eq!(Span::frame_of(1, 48000), 640);
    // 32000 / 75 is 426.67: the nearest frame, and the same one for the end of one and the start of the next
    assert_eq!(Span::frame_of(1, 32000), 427);
    assert_eq!(Span::frame_of(2, 32000), 853);
    assert_eq!(Span::frame_of(3, 32000), 1280);
    assert_eq!(Span::frame_of(0, 32000), 0);
}

#[test]
fn one_stretch_plays_from_its_start_to_its_end_and_nothing_else() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let (path, values) = disc(dir.path(), 44100, 6, 11);
    let device = device();
    let events = run(&device, vec![piece(&path, 75, Some(225))], None);
    assert_eq!(
        events.last(),
        Some(&Event::Ended(EndReason::QueueDone)),
        "{events:?}"
    );
    let got = received(&device, 0);
    assert_eq!(got.len(), 150 * 44100 / 75 * 2, "two seconds, no more");
    assert_same(&stretch(&values, 44100, 75, Some(225)), &got, "the stretch");
}

#[test]
fn a_stretch_with_no_end_plays_to_the_end_of_the_file() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let (path, values) = disc(dir.path(), 44100, 4, 12);
    let device = device();
    run(&device, vec![piece(&path, 150, None)], None);
    assert_same(
        &stretch(&values, 44100, 150, None),
        &received(&device, 0),
        "the last stretch",
    );
}

/// Three stretches that make a disc: one opening of the device, and what it received is the file, sample
/// by sample, across both changes. Once at 44.1 kHz (588 frames to a unit) and once at 32 kHz, where
/// a unit is not a whole number of frames.
#[test]
fn stretches_of_one_file_join_without_loss_or_repeat_and_the_stream_stays_open() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for (rate, seed) in [(44100u32, 21u64), (32000, 22)] {
        let (path, values) = disc(dir.path(), rate, 9, seed);
        let device = device();
        let events = run(
            &device,
            vec![
                piece(&path, 0, Some(250)),
                piece(&path, 250, Some(401)),
                piece(&path, 401, None),
            ],
            None,
        );
        assert_eq!(
            events.last(),
            Some(&Event::Ended(EndReason::QueueDone)),
            "{events:?}"
        );
        assert_eq!(started(&events), vec![0, 1, 2], "{events:?}");
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::Underrun { .. } | Event::TrackFailed { .. })),
            "{events:?}"
        );
        let state = device.state.lock().unwrap();
        assert_eq!(state.opens.len(), 1, "one stream for the whole disc at {rate} Hz");
        assert_eq!(state.drained, 1, "closed once, at the end");
        drop(state);
        assert_same(&values, &received(&device, 0), &format!("the disc at {rate} Hz"));
    }
}

/// A device that holds the writer where a stretch ends: when the first write after exactly `boundary`
/// frames comes, it says so and waits to be let go. At that moment the player has told the next track
/// started and the device has exactly the frames of the first stretch.
#[derive(Clone)]
struct Gate {
    caps: Capabilities,
    boundary: u64,
    inner: Arc<(Mutex<GateState>, Condvar)>,
}

#[derive(Default)]
struct GateState {
    bytes: Vec<u8>,
    reached: bool,
    crossed: bool,
    released: bool,
}

impl Output for Gate {
    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        Ok(self.caps.clone())
    }
    fn open(&mut self, _: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        Ok(Box::new(self.clone()))
    }
}

impl Sink for Gate {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        let (lock, wake) = &*self.inner;
        let mut state = lock.lock().unwrap();
        let have = (state.bytes.len() / FRAME_BYTES) as u64;
        let give = (frames.len() / FRAME_BYTES) as u64;
        if have == self.boundary && !state.released {
            state.reached = true;
            wake.notify_all();
            while !state.released {
                state = wake.wait(state).unwrap();
            }
        } else if have < self.boundary && have + give > self.boundary {
            state.crossed = true;
            wake.notify_all();
        }
        state.bytes.extend_from_slice(frames);
        Ok(Written {
            frames: give as usize,
            underrun: false,
        })
    }
    fn pause(&mut self, _: bool) -> Result<(), DeviceError> {
        Ok(())
    }
    fn drain(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
    fn discard(&mut self) {}
}

struct LetGo(Arc<(Mutex<GateState>, Condvar)>);

impl Drop for LetGo {
    fn drop(&mut self) {
        let (lock, wake) = &*self.0;
        if let Ok(mut state) = lock.lock() {
            state.released = true;
        }
        wake.notify_all();
    }
}

#[test]
fn the_next_track_starts_on_the_exact_frame_where_the_stretch_ends() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for (rate, seed) in [(44100u32, 31u64), (32000, 32)] {
        let (path, _) = disc(dir.path(), rate, 5, seed);
        let boundary = Span::frame_of(201, rate);
        let inner: Arc<(Mutex<GateState>, Condvar)> = Arc::default();
        let player = Player::start_guarded(
            Box::new(Gate {
                caps: caps(&[Sample::S16], &[32000, 44100], &[2]),
                boundary,
                inner: inner.clone(),
            }),
            vec![piece(&path, 0, Some(201)), piece(&path, 201, None)],
            Options::default(),
            None,
            false,
            || {},
        );
        let (lock, wake) = &*inner;
        // however the test ends, the writer is let go, so that the player can be dropped
        let _let_go = LetGo(inner.clone());
        let mut state = lock.lock().unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while !state.reached && !state.crossed && std::time::Instant::now() < end {
            state = wake.wait_timeout(state, Duration::from_millis(100)).unwrap().0;
        }
        assert!(
            !state.crossed,
            "{rate} Hz: a write went across the end of the first stretch"
        );
        assert!(
            state.reached,
            "{rate} Hz: the device never held exactly {boundary} frames"
        );
        assert_eq!(state.bytes.len() as u64, boundary * FRAME_BYTES as u64);
        let seen: Vec<Event> = player.events().try_iter().collect();
        assert_eq!(
            started(&seen),
            vec![0, 1],
            "{rate} Hz: the second track has started: {seen:?}"
        );
        assert!(seen.contains(&Event::TrackFinished { index: 0 }), "{seen:?}");
        state.released = true;
        wake.notify_all();
        drop(state);
        player.stop();
    }
}

#[test]
fn the_position_counts_from_the_start_of_the_stretch_and_a_seek_stays_inside_it() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let (path, values) = disc(dir.path(), 44100, 8, 41);
    let mut slow = device();
    slow.write_delay = Duration::from_millis(5);
    slow.max_frames = 2000;
    let player = Player::start_guarded(
        Box::new(slow.clone()),
        vec![piece(&path, 150, Some(450)), piece(&path, 450, None)],
        Options::default(),
        Some((0, 500_000_000)),
        false,
        || {},
    );
    // starts half a second into the stretch: nothing before that is written
    let first = match player.events().recv_timeout(Duration::from_secs(20)).unwrap() {
        Event::TrackStarted { index, .. } => index,
        other => panic!("{other:?}"),
    };
    assert_eq!(first, 0);
    let start = Span::frame_of(150, 44100);
    let end = Span::frame_of(450, 44100);
    wait_pos(&player, 22050 + 4000);
    let at = player.position();
    assert_eq!(at.index, 0);
    assert!(
        at.frames >= 22050 && at.frames < end - start,
        "relative to the stretch: {at:?}"
    );
    // a seek to a frame of the stretch moves the sound to that frame of the stretch
    player.seek(0, 3000);
    wait_pos(&player, 3000 + 4000);
    player.stop();
    let state = slow.state.lock().unwrap();
    let got = from_bytes(&state.received[0], Sample::S16);
    let first_frame = start as usize + 22050;
    assert_eq!(
        &got[..2 * 1000],
        &values[first_frame * 2..(first_frame + 1000) * 2],
        "began half a second into the stretch"
    );
    let mark = state.marks.last().copied().unwrap() / 2;
    assert_eq!(
        &got[mark..mark + 2 * 1000],
        &values[(start as usize + 3000) * 2..(start as usize + 4000) * 2],
        "the seek counts from the start of the stretch"
    );
}
