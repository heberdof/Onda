mod common;
use common::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use onda_exclusivo::*;

/// Plain rounding, saturating at the ends, on values chosen to be at the edges.
#[test]
fn floats_round_plainly_and_saturate() {
    barrier();
    // (value, bits, expected)
    let cases: [(f64, u32, i32); 16] = [
        (1.5, 32, i32::MAX),
        (-1.5, 32, i32::MIN),
        (1.0, 32, i32::MAX),
        (-1.0, 32, i32::MIN),
        (0.5, 32, 1 << 30),
        (-0.5, 32, -(1 << 30)),
        (0.0, 32, 0),
        (1e-10, 32, 0),
        (f64::INFINITY, 32, i32::MAX),
        (f64::NEG_INFINITY, 32, i32::MIN),
        (f64::NAN, 32, 0),
        (1.5, 24, 8388607),
        (-1.5, 24, -8388608),
        (1.0 / 16777216.0, 24, 1), // half a step rounds away from zero
        (-1.0 / 16777216.0, 24, -1),
        (0.49999 / 32768.0, 16, 0),
    ];
    for (x, bits, want) in cases {
        assert_eq!(float_to_int(x, bits), want, "{x} at {bits} bits");
    }
    assert_eq!(float_to_int(1.5 / 32768.0, 16), 2);
    assert_eq!(float_to_int(2.5 / 32768.0, 16), 3);
    assert_eq!(float_to_int(-2.5 / 32768.0, 16), -3);
}

/// Floats in a file reach the device as integers at its largest size, by that rounding, and a value
/// above full scale does not wrap. The promise shown is "Direto".
#[test]
fn float_values_through_the_whole_path() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f.wav");
    let tiny = 2f32.powi(-32);
    let values: Vec<f32> = vec![
        1.5,
        -1.5,
        1.0,
        -1.0,
        0.5,
        -0.5,
        0.25,
        0.0,
        tiny,
        -tiny,
        1e-10,
        3.0e9,
        -3.0e9,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.99999994,
        -0.99999994,
    ];
    let mut values = values;
    if values.len() % 2 == 1 {
        values.push(0.0);
    }
    write_wav_float(&path, &values, 48000, 2);
    // Written out by hand from the rules, not by the code under test.
    let at = |bits: u32| -> Vec<i32> {
        let full = 2f64.powi(bits as i32 - 1);
        values
            .iter()
            .map(|v| (*v as f64 * full).round().clamp(-full, full - 1.0) as i32)
            .collect()
    };
    assert_eq!(&at(32)[..4], &[i32::MAX, i32::MIN, i32::MAX, i32::MIN]);
    for (sample, bits) in [(Sample::S32, 32), (Sample::S24, 24), (Sample::S16, 16)] {
        let fake = Fake::new(caps(&[sample], &[48000], &[2]));
        let state = fake.state.clone();
        let events = play(fake, &[path.clone()]);
        let guarantee = events.iter().find_map(|e| match e {
            Event::TrackStarted { guarantee, .. } => Some(*guarantee),
            _ => None,
        });
        assert_eq!(guarantee, Some(Guarantee::Direct));
        assert_same(
            &at(bits),
            &from_bytes(&state.lock().unwrap().received[0], sample),
            &format!("floats to {bits}"),
        );
    }
    // The largest size is chosen among what the device has, on a real file device too.
    let (device, outs) = numbered(1);
    play(device, &[path]);
    assert_same(
        &at(32),
        &from_bytes(&std::fs::read(&outs[0]).unwrap(), Sample::S32),
        "floats to the file device",
    );
    print_totals("float");
}

fn reference(path: &std::path::Path, sample: Sample) -> Vec<u8> {
    // What the decoder gives, only interleaved by GStreamer's own converter (the same format in, the
    // same format out), pulled by the test: an independent reading to compare with.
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
    while let Ok(s) = sink.pull_sample() {
        out.extend_from_slice(&s.buffer().unwrap().map_readable().unwrap());
    }
    p.set_state(gst::State::Null).unwrap();
    out
}

fn noise_tone(frames: usize) -> Vec<i32> {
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

/// A real lossy format end to end: encoded here, decoded by whatever decoder GStreamer picks, written
/// to the file device as the decoder gave it (integers as they come, floats rounded and saturated).
#[test]
fn lossy_formats_end_to_end() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let values = noise_tone(44100);
    for (ext, chain) in [("ogg", "vorbisenc ! oggmux"), ("mp3", "lamemp3enc")] {
        let path = dir.path().join(format!("l.{ext}"));
        encode_lossy(&path, &values, 44100, 2, chain);
        let (device, outs) = numbered(1);
        let events = play(device, &[path.clone()]);
        let (file, guarantee, agreement) = events
            .iter()
            .find_map(|e| match e {
                Event::TrackStarted {
                    file,
                    guarantee,
                    agreement,
                    ..
                } => Some((*file, *guarantee, *agreement)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{ext}: {events:?}"));
        assert_eq!(guarantee, Guarantee::Direct, "{ext}");
        eprintln!(
            "LOSSY {ext}: the decoder gave {:?}, written as {:?}",
            file.sample, agreement.device.sample
        );
        let reference = reference(&path, file.sample);
        assert!(!reference.is_empty());
        let got = from_bytes(&std::fs::read(&outs[0]).unwrap(), agreement.device.sample);
        let expected: Vec<i32> = match file.sample {
            Sample::F32 => reference
                .chunks_exact(4)
                .map(|c| {
                    let x = f32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f64;
                    (x * 2f64.powi(31))
                        .round()
                        .clamp(-(2f64.powi(31)), 2f64.powi(31) - 1.0) as i32
                })
                .collect(),
            s => {
                let shift = agreement.device.sample.bits() - s.bits();
                from_bytes(&reference, s).iter().map(|v| v << shift).collect()
            }
        };
        assert_same(&expected, &got, ext);
    }
    print_totals("lossy");
}
