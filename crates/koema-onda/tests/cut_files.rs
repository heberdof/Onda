//! Which files are said to be cut: the ones that stop before their own end, and never a whole one.

mod common;

use std::path::Path;

use common::*;
use koema_onda::{cut, probe, track::Track};

fn shorten(path: &Path, to: u64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_len(to).unwrap();
}

fn size(path: &Path) -> u64 {
    std::fs::metadata(path).unwrap().len()
}

/// Seconds left in a file that was cut.
fn left(path: &Path) -> Option<f64> {
    cut::left(path).map(|nanos| nanos as f64 / 1e9)
}

/// A `.flac` of `seconds` made with these properties of the encoder.
fn flac(path: &Path, seconds: f64, properties: &str) {
    run_to_end(&format!(
        "audiotestsrc wave=pink-noise num-buffers={} samplesperbuffer=1024 ! audio/x-raw,rate=44100,channels=2 ! audioconvert ! flacenc {properties} ! filesink location=\"{}\"",
        (seconds * 44100.0 / 1024.0).ceil(),
        path.display()
    ));
}

#[test]
fn a_wav_that_stops_before_its_end_is_cut_and_a_length_put_by_a_pipe_is_not_believed() {
    setup();
    let dir = temp();
    let path = path_in(&dir, "a.wav");
    let says = |data: u32, keep: Option<u64>| {
        write_wav(&path, 44100, &[500; 44100 * 2]);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[40..44].copy_from_slice(&data.to_le_bytes());
        std::fs::write(&path, bytes).unwrap();
        keep.inspect(|&keep| shorten(&path, keep));
        left(&path)
    };
    let data = 44100 * 2 * 4;
    assert_eq!(says(data, None), None);
    for (keep, seconds) in [(44 + u64::from(data) / 2, 1.0), (64, 0.0), (44 + 317_520, 1.8)] {
        let found = says(data, Some(keep)).expect("it is cut");
        assert!((found - seconds).abs() < 0.001, "{found} of {seconds}");
    }
    // what programs put when they do not know the length, and one that counts the header with the sound
    for unknown in [
        0,
        0xFFFF_FFFF,
        0xFFFF_FFDB,
        0xFFFF_F000,
        0x8000_0000,
        0x7FFF_FFFF,
        0x7FFF_F000,
        0x7FFF_0000,
    ] {
        assert_eq!(says(unknown, None), None, "{unknown:#x}");
    }
    assert_eq!(says(data + 44, None), None);
    // cut before there is any sound
    assert_eq!(says(data, Some(30)), None);
    // one that a program really wrote to a pipe
    let pipe = std::process::Command::new("sh")
        .args(["-c", "gst-launch-1.0 -q audiotestsrc num-buffers=50 ! audio/x-raw,rate=44100,channels=2 ! wavenc ! fdsink | cat > \"$1\"", "sh"])
        .arg(&path)
        .status();
    assert!(pipe.unwrap().success() && size(&path) > 100_000);
    assert_eq!(left(&path), None);
}

#[test]
fn a_flac_that_stops_before_its_end_is_cut_wherever_that_is() {
    setup();
    let dir = temp();
    let path = path_in(&dir, "a.flac");
    for properties in [
        "",
        "blocksize=576 streamable-subset=false",
        "blocksize=16384 streamable-subset=false",
        "quality=8",
    ] {
        flac(&path, 10.0, properties);
        let whole = size(&path);
        assert_eq!(left(&path), None, "{properties} whole");
        let bytes = std::fs::read(&path).unwrap();
        // from one tenth to nearly all of it
        for part in 5..49 {
            let part = f64::from(part) / 50.0;
            std::fs::write(&path, &bytes[..(whole as f64 * part) as usize]).unwrap();
            let found = left(&path).unwrap_or_else(|| panic!("{properties} at {part}"));
            assert!(
                (found - 10.0 * part).abs() < 1.0,
                "{properties} at {part}: {found}"
            );
        }
    }
}

#[test]
fn a_whole_flac_is_not_called_cut_whatever_comes_after_it() {
    setup();
    let dir = temp();
    let path = path_in(&dir, "a.flac");
    // one frame, a few, and many
    for seconds in [0.05, 0.3, 6.0] {
        flac(&path, seconds, "");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(left(&path), None, "{seconds}");
        // a mark after the sound, and a picture, which may look like anything
        for long in [128, 300_000, 5_000_000] {
            let mut seed = 7u32;
            let noise = std::iter::repeat_with(|| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            });
            let more: Vec<u8> = bytes.iter().copied().chain(noise.take(long)).collect();
            std::fs::write(&path, more).unwrap();
            assert_eq!(left(&path), None, "{seconds} s and {long} bytes");
        }
        // an encoder may count the last frame, which is short, as the smallest
        let mut short = bytes.clone();
        short[8..10].copy_from_slice(&16u16.to_be_bytes());
        std::fs::write(&path, &short).unwrap();
        assert_eq!(left(&path), None, "{seconds} s with a short frame");
        if seconds == 6.0 {
            std::fs::write(&path, &short[..short.len() / 2]).unwrap();
            assert!(left(&path).is_some());
        }
        // one that does not say how long it is, cut or not
        let mut unknown = bytes.clone();
        unknown[21] &= 0xF0;
        unknown[22..26].fill(0);
        for keep in [bytes.len(), bytes.len() / 2 + 60] {
            std::fs::write(&path, &unknown[..keep.min(bytes.len())]).unwrap();
            assert_eq!(left(&path), None);
        }
    }
}

#[test]
fn a_file_of_nothing_but_zeros_after_its_start_is_soon_done_with() {
    setup();
    let dir = temp();
    // of a `.flac`, the first piece is whole, and says that there is a second of sound
    let mut flac = [&b"fLaC\0\0\0\x22"[..], &[0x10, 0, 0x10, 0], &[0; 30]].concat();
    flac[18..26].copy_from_slice(&(44100u64 << 44 | 44100).to_be_bytes());
    for (name, start) in [("a.wav", &b"RIFF\0\0\0\0WAVE"[..]), ("a.flac", &flac)] {
        let path = path_in(&dir, name);
        std::fs::write(&path, start).unwrap();
        shorten(&path, 1 << 28);
        let began = std::time::Instant::now();
        assert_eq!(left(&path), None);
        assert!(began.elapsed().as_secs() < 2, "{name}: {:?}", began.elapsed());
    }
}

#[test]
fn no_whole_file_is_said_to_be_cut_and_a_song_of_a_sheet_only_if_it_loses_sound() {
    setup();
    let dir = temp();
    let read = |path: &Path, cue| {
        let mut track = Track {
            cue,
            ..Track::from_path(path)
        };
        probe::fill(&mut track, dir.path());
        (track.cut, track.problem)
    };
    for &format in FORMATS {
        let path = path_in(&dir, &format!("whole.{}", format.extension));
        make_tone(&path, format, 2.0, 440, "");
        assert_eq!(read(&path, None), (false, None), "{}", format.name);
    }
    // the ones that do not say it for certain are not told
    for &format in &FORMATS[2..5] {
        let path = path_in(&dir, &format!("half.{}", format.extension));
        make_tone(&path, format, 4.0, 440, "");
        shorten(&path, size(&path) / 2);
        assert_eq!(read(&path, None), (false, None), "half of {}", format.name);
    }
    let path = path_in(&dir, "whole.flac");
    make_tone(&path, FORMATS[0], 12.0, 440, "");
    shorten(&path, size(&path) / 2);
    let song = |from, to| {
        let second = onda_exclusivo::UNITS_PER_SECOND;
        Some(onda_exclusivo::Span {
            from: from * second,
            to: Some(to * second),
        })
    };
    assert!(read(&path, None).0);
    assert!(!read(&path, song(0, 4)).0, "all of it is there");
    assert!(read(&path, song(4, 8)).0);
}
