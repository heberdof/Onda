mod common;
use common::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use onda_exclusivo::*;
use std::path::Path;
use std::time::Duration;

fn tone(frames: usize) -> Vec<i32> {
    let mut v = Vec::new();
    for f in 0..frames {
        let t = f as f64 / 44100.0;
        let s = (t * 440.0 * std::f64::consts::TAU).sin() * 20000.0
            + (t * 3300.0 * std::f64::consts::TAU).sin() * 6000.0;
        v.push(s as i32);
        v.push((s * 0.5) as i32);
    }
    v
}

/// What the decoder gives when asked to play from `frame` (None: from the start), read by an
/// independent pipeline of the test that makes its own flushing, accurate seek to that time.
fn reference(path: &Path, sample: Sample, frame: Option<u64>) -> Vec<u8> {
    let name = match sample {
        Sample::S16 => "S16LE",
        Sample::S32 => "S32LE",
        Sample::F32 => "F32LE",
        _ => panic!("not expected from this decoder"),
    };
    let p = gst::parse::launch(&format!(
        "filesrc location=\"{}\" ! decodebin ! audioconvert ! audio/x-raw,format={name},layout=interleaved ! appsink name=out sync=false",
        path.display()
    ))
    .unwrap()
    .downcast::<gst::Pipeline>()
    .unwrap();
    let sink = p.by_name("out").unwrap().downcast::<gst_app::AppSink>().unwrap();
    p.set_state(gst::State::Playing).unwrap();
    let mut out = Vec::new();
    if let Some(f) = frame {
        // Asked from the middle of the playing, as the player is: pull a few buffers first.
        for _ in 0..8 {
            let _ = sink.pull_sample();
        }
        let ns = (f as u128 * 1_000_000_000).div_ceil(44100) as u64;
        p.seek_simple(
            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
            gst::ClockTime::from_nseconds(ns),
        )
        .unwrap();
    }
    while let Ok(s) = sink.pull_sample() {
        out.extend_from_slice(&s.buffer().unwrap().map_readable().unwrap());
    }
    p.set_state(gst::State::Null).unwrap();
    out
}

fn as_device(bytes: &[u8], file: Sample, device: Sample) -> Vec<i32> {
    match file {
        Sample::F32 => bytes
            .chunks_exact(4)
            .map(|c| {
                let x = f32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f64;
                (x * 2f64.powi(31))
                    .round()
                    .clamp(-(2f64.powi(31)), 2f64.powi(31) - 1.0) as i32
            })
            .collect(),
        s => from_bytes(bytes, s)
            .iter()
            .map(|v| v << (device.bits() - s.bits()))
            .collect(),
    }
}

/// A lossy file has no original samples to be faithful to: what is written from the frame on is
/// what the same decoder gives when asked to play from there, and nothing from before the seek is
/// written after it.
#[test]
fn after_a_seek_the_device_receives_what_the_decoder_gives_from_there() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let values = tone(44100);
    let total = 44100u64;
    for (ext, chain) in [
        ("ogg", "vorbisenc ! oggmux"),
        ("mp3", "lamemp3enc"),
        ("m4a", "avenc_aac ! mp4mux"),
    ] {
        let path = dir.path().join(format!("l.{ext}"));
        encode_lossy(&path, &values, 44100, 2, chain);
        for (scenario, wait, target) in [
            ("forward", 5000, 30000),
            ("backward", 30000, 5000),
            ("to the start", 20000, 0),
            ("the last frames", 5000, total - 100),
            ("past the end", 5000, total + 9000),
        ] {
            let mut fake = Fake::new(caps(&[Sample::S16, Sample::S24, Sample::S32], &[44100], &[2]));
            fake.max_frames = 400;
            fake.write_delay = Duration::from_millis(3);
            let state = fake.state.clone();
            let player = Player::start(Box::new(fake), vec![path.clone()]);
            let mut events = events_until(&player, |e| matches!(e, Event::TrackStarted { .. }));
            wait_pos(&player, wait);
            player.seek(0, target);
            events.extend(finish(&player));
            let what = format!("{ext}, {scenario}");
            assert_eq!(
                events.last(),
                Some(&Event::Ended(EndReason::QueueDone)),
                "{what}: {events:?}"
            );
            let (file, device) = events
                .iter()
                .find_map(|e| match e {
                    Event::TrackStarted { file, device, .. } => Some((file.sample, device.sample)),
                    _ => None,
                })
                .unwrap();
            let got = parts(&state, 0);
            assert_eq!(got.len(), 2, "{what}: one seek");
            // From the start, then from the frame: each is what the decoder gives.
            let whole = as_device(&reference(&path, file, None), file, device);
            let before = from_bytes(&got[0], device);
            assert_same(
                &whole[..before.len()],
                &before,
                &format!("{what}: before the seek"),
            );
            let after = from_bytes(&got[1], device);
            let want = if target >= total {
                Vec::new()
            } else {
                as_device(&reference(&path, file, Some(target)), file, device)
            };
            assert_same(&want, &after, &format!("{what}: from the frame"));
        }
    }
    print_totals("seek lossy");
}

/// A lossy file started at a place: the first bytes the device gets are what the decoder gives from
/// there, and nothing from before it is written.
#[test]
fn a_lossy_track_started_at_a_place_writes_what_the_decoder_gives_from_there() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let values = tone(44100);
    for (ext, chain) in [
        ("ogg", "vorbisenc ! oggmux"),
        ("mp3", "lamemp3enc"),
        ("m4a", "avenc_aac ! mp4mux"),
    ] {
        let path = dir.path().join(format!("s.{ext}"));
        encode_lossy(&path, &values, 44100, 2, chain);
        let fake = Fake::new(caps(&[Sample::S16, Sample::S24, Sample::S32], &[44100], &[2]));
        let state = fake.state.clone();
        let frame = 20000u64;
        let player = Player::start_from(
            Box::new(fake),
            vec![path.clone()],
            Options::default(),
            Some((0, frame * 1_000_000_000 / 44100)),
            || {},
        );
        let events = finish(&player);
        let (file, device) = events
            .iter()
            .find_map(|e| match e {
                Event::TrackStarted { file, device, .. } => Some((file.sample, device.sample)),
                _ => None,
            })
            .unwrap();
        let s = state.lock().unwrap();
        assert_eq!(s.marks, vec![0], "{ext}: nothing before the place");
        let want = as_device(&reference(&path, file, Some(frame)), file, device);
        assert_same(
            &want,
            &from_bytes(&s.received[0], device),
            &format!("{ext} started at a frame"),
        );
    }
}
