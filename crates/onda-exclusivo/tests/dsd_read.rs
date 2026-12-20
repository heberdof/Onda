mod common;
mod dsdfiles;
use common::*;
use onda_exclusivo::*;
use std::path::Path;

const DSD64: u32 = 2822400;
const DSD128: u32 = 5644800;

/// A device that takes DSD in one-byte words (one byte of each channel per frame), at the rates
/// of DSD64 and DSD128 in that layout.
fn byte_device() -> Fake {
    let mut c = caps(&[Sample::S32], &[44100, 352800, 705600], &[1, 2]);
    c.dsd = vec![DsdLayout::U8];
    Fake::new(c)
}

fn write(path: &Path, sound: &[Vec<u8>], rate: u32) {
    if path.extension().unwrap() == "dsf" {
        dsdfiles::write_dsf(path, sound, rate, true);
    } else {
        dsdfiles::write_dff(path, sound, rate, false);
    }
}

/// What a device that takes one-byte words received from the files, as the bytes of each channel.
fn received(files: &[&Path]) -> (Vec<Event>, Vec<Vec<Vec<u8>>>) {
    let fake = byte_device();
    let state = fake.state.clone();
    let events = play(fake, &files.iter().map(|p| p.to_path_buf()).collect::<Vec<_>>());
    let s = state.lock().unwrap();
    let channels = s.opens.first().map_or(1, |o| o.channels as usize);
    (
        events,
        s.received
            .iter()
            .map(|r| dsdfiles::unregroup(r, channels, 1, false))
            .collect(),
    )
}

/// The bits the device gets are the bits of the file: `.dsf` and `.dff`, one and two channels,
/// DSD64 and DSD128, with a length that fills no block and no word, every bit compared.
#[test]
fn what_the_device_receives_is_what_the_file_holds() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let (mut bits, mut different, mut files) = (0u64, 0u64, 0);
    for ext in ["dsf", "dff"] {
        for channels in [1usize, 2] {
            for rate in [DSD64, DSD128] {
                for bytes in [9427usize, 4096 * 3, 1] {
                    let sound = dsdfiles::bits(channels, bytes, rate as u64 + bytes as u64);
                    let path = dir.path().join(format!("t.{ext}"));
                    write(&path, &sound, rate);
                    let (events, got) = received(&[&path]);
                    let started: Vec<_> = events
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
                        .collect();
                    assert_eq!(started.len(), 1, "{ext} {channels} {rate}: {events:?}");
                    let (file, device, agreement, guarantee) = started[0];
                    assert_eq!(file.sample, Sample::Dsd1);
                    assert_eq!((file.rate, file.channels), (rate, channels as u32));
                    assert_eq!(
                        device,
                        DeviceFormat {
                            sample: Sample::Dsd(DsdLayout::U8),
                            rate: rate / 8,
                            channels: channels as u32
                        }
                    );
                    assert_eq!(agreement.dsd, Some(DsdMode::Native(DsdLayout::U8)));
                    assert_eq!(guarantee, Guarantee::BitPerfect);
                    assert_eq!(got.len(), 1);
                    let (n, d) = dsdfiles::compare(&sound, &got[0]);
                    assert_eq!(d, 0, "{ext} {channels}ch {rate} {bytes}: {d} of {n} bits differ");
                    bits += n;
                    different += d;
                    files += 1;
                }
            }
        }
    }
    eprintln!("COUNTS dsd_read: {files} files, compared {bits} bits, {different} differ");
}

/// A `.dsf` that holds its first bit in bit 7 (the other order the format allows) gives the
/// same sound as one that holds it in bit 0.
#[test]
fn both_bit_orders_of_a_dsf_give_the_same_bits() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let sound = dsdfiles::bits(2, 9000, 77);
    for lsb in [true, false] {
        let path = dir.path().join("t.dsf");
        dsdfiles::write_dsf(&path, &sound, DSD64, lsb);
        let (_, got) = received(&[&path]);
        assert_eq!(dsdfiles::compare(&sound, &got[0]).1, 0, "lsb first: {lsb}");
    }
}

/// The tests' own files are read by programs that are not ours, with the rate and channels meant.
#[test]
fn the_files_are_read_the_same_way_by_a_program_that_is_not_ours() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let sound = dsdfiles::bits(2, 9427, 5);
    let mut witnessed = 0;
    for (ext, codec) in [("dsf", "dsd_lsbf_planar"), ("dff", "dsd_msbf")] {
        let path = dir.path().join(format!("w.{ext}"));
        write(&path, &sound, DSD64);
        let out = std::process::Command::new("ffprobe")
            .env_clear()
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_name,sample_rate,channels",
            ])
            .args(["-of", "default=nw=1"])
            .arg(&path)
            .output();
        let Ok(out) = out else { continue };
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        // ffprobe counts bytes per second of each channel: DSD64 is 352800.
        for line in [
            format!("codec_name={codec}"),
            "sample_rate=352800".into(),
            "channels=2".into(),
        ] {
            assert!(
                text.lines().any(|l| l == line),
                "{ext}: ffprobe said {text:?}, not {line}"
            );
        }
        witnessed += 1;
        if ext == "dff" {
            // The bytes ffmpeg's reader takes out of the `.dff` are the bytes the test put in.
            let raw = dir.path().join("w.raw");
            let ok = std::process::Command::new("ffmpeg")
                .env_clear()
                .args(["-v", "error", "-i"])
                .arg(&path)
                .args(["-map", "0:a", "-c", "copy", "-f", "data"])
                .arg(&raw)
                .status()
                .map(|s| s.success());
            if ok.unwrap_or(false) {
                let want: Vec<u8> = (0..9427).flat_map(|i| [sound[0][i], sound[1][i]]).collect();
                assert_eq!(std::fs::read(&raw).unwrap(), want);
            }
        }
    }
    eprintln!("WITNESS dsd_read: {witnessed} files read by ffprobe");
}

/// A compressed `.dff` (DST) is refused with a message that says so; broken files are not played.
#[test]
fn a_compressed_dff_and_broken_files_are_not_played() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let sound = dsdfiles::bits(2, 9000, 4);
    let failed = |path: &Path| -> String {
        let fake = byte_device();
        let state = fake.state.clone();
        let events = play(fake, &[path.to_path_buf()]);
        assert!(
            state.lock().unwrap().received.iter().all(|r| r.is_empty()),
            "{events:?}"
        );
        events
            .iter()
            .find_map(|e| match e {
                Event::TrackFailed { error, .. } => Some(error.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{events:?}"))
    };
    let dst = dir.path().join("c.dff");
    dsdfiles::write_dff(&dst, &sound, DSD64, true);
    let message = failed(&dst);
    assert!(
        message.contains("compressed") && message.contains("DST"),
        "{message}"
    );

    // A `.dff` cut short: the part that is there is played, then the track fails.
    let whole = dir.path().join("w.dff");
    dsdfiles::write_dff(&whole, &sound, DSD64, false);
    let cut = dir.path().join("cut.dff");
    let b = std::fs::read(&whole).unwrap();
    std::fs::write(&cut, &b[..b.len() / 2]).unwrap();
    let fake = byte_device();
    let state = fake.state.clone();
    let events = play(fake, &[cut]);
    let got = dsdfiles::unregroup(&state.lock().unwrap().received[0], 2, 1, false);
    assert!(got[0].len() < 9000 && !got[0].is_empty(), "{}", got[0].len());
    assert_eq!(
        got[0][..],
        sound[0][..got[0].len()],
        "what was played is the start of the file"
    );
    assert!(
        events.iter().any(|e| matches!(e, Event::TrackFailed { .. })),
        "{events:?}"
    );

    // Not a DSD file at all, with the name of one.
    let junk = dir.path().join("j.dsf");
    std::fs::write(&junk, b"nothing like it").unwrap();
    let message = failed(&junk);
    assert!(!message.is_empty());
}

// ---- headers that lie ----

fn ck(id: &[u8; 4], declared: u64, body: &[u8]) -> Vec<u8> {
    let mut v = id.to_vec();
    v.extend(declared.to_be_bytes());
    v.extend(body);
    if body.len() % 2 == 1 {
        v.push(0);
    }
    v
}

fn prop(rate: u32, channels: u16) -> Vec<u8> {
    let mut p = b"SND ".to_vec();
    p.extend(ck(b"FS  ", 4, &rate.to_be_bytes()));
    let mut c = channels.to_be_bytes().to_vec();
    c.extend(b"SLFTSRGT");
    p.extend(ck(b"CHNL", c.len() as u64, &c));
    p.extend(ck(b"CMPR", 4 + 15, b"DSD \x0enot compressed"));
    p
}

/// A `.dff` from raw pieces: the declared size of the whole, then the chunks as given.
fn raw_dff(declared: u64, chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut v = b"FRM8".to_vec();
    v.extend(declared.to_be_bytes());
    v.extend(b"DSD ");
    chunks.iter().for_each(|c| v.extend(c));
    v
}

/// Plays a bad file and then a good one: the bad one must end in `TrackFailed` with a message,
/// nothing of it reaches the device, no panic and no hang (the player must still say `Ended`
/// within a short time), and the next track plays whole.
fn must_fail_then_go_on(name: &str, bad: Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let good = dsdfiles::bits(2, 3000, 6);
    let (pb, pg) = (dir.path().join("bad.dff"), dir.path().join("good.dff"));
    std::fs::write(&pb, bad).unwrap();
    dsdfiles::write_dff(&pg, &good, DSD64, false);
    let fake = byte_device();
    let state = fake.state.clone();
    let player = Player::start(Box::new(fake), vec![pb, pg]);
    let mut events = Vec::new();
    loop {
        let e = player
            .events()
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_else(|e| panic!("{name}: the player died or hung ({e:?}): {events:?}"));
        let end = matches!(e, Event::Ended(_));
        events.push(e);
        if end {
            break;
        }
    }
    let message = events.iter().find_map(|e| match e {
        Event::TrackFailed { index: 0, error } => Some(error.clone()),
        _ => None,
    });
    assert!(message.is_some_and(|m| !m.is_empty()), "{name}: {events:?}");
    let s = state.lock().unwrap();
    assert_eq!(
        s.received.len(),
        1,
        "{name}: only the good track reaches the device"
    );
    let got = dsdfiles::unregroup(&s.received[0], 2, 1, false);
    assert_eq!(dsdfiles::compare(&good, &got).1, 0, "{name}");
}

#[test]
fn a_frm8_size_at_the_largest_number_fails_the_track() {
    barrier();
    must_fail_then_go_on("frm8 max", raw_dff(u64::MAX, &[ck(b"PROP", 0, b"")]));
}

#[test]
fn a_chunk_that_takes_the_position_to_the_top_fails_the_track() {
    barrier();
    // The first chunk starts at 16: its body at 28; this size puts the next position at MAX - 2.
    let near = u64::MAX - 30;
    must_fail_then_go_on("position at the top", raw_dff(100, &[ck(b"FVER", near, b"")]));
}

#[test]
fn lying_headers_fail_the_track_and_the_queue_goes_on() {
    barrier();
    let data = ck(b"DSD ", 8, &[0x55; 8]);
    let with = |p: Vec<u8>| raw_dff(1000, &[ck(b"PROP", p.len() as u64, &p), data.clone()]);
    must_fail_then_go_on("0 channels", with(prop(DSD64, 0)));
    must_fail_then_go_on("65535 channels", with(prop(DSD64, 65535)));
    must_fail_then_go_on("rate 0", with(prop(0, 2)));
    must_fail_then_go_on("rate 7", with(prop(7, 2)));
    // A PROP larger than any real one (a real one has a few dozen bytes).
    let mut big = prop(DSD64, 2);
    big.extend(ck(b"JUNK", 300_000, &vec![0u8; 300_000]));
    must_fail_then_go_on("a huge PROP", with(big));
    // A property whose size runs past the PROP.
    let mut p = b"SND ".to_vec();
    p.extend(ck(b"FS  ", 1 << 40, &DSD64.to_be_bytes()));
    must_fail_then_go_on("a property past its PROP", with(p));
    let mut p = b"SND ".to_vec();
    p.extend(ck(b"FS  ", u64::MAX, &DSD64.to_be_bytes()));
    must_fail_then_go_on("a property of the largest size", with(p));
    // Only the 16-byte header.
    must_fail_then_go_on("only the header", raw_dff(4, &[]));
    must_fail_then_go_on("less than the header", b"FRM8\0\0".to_vec());
    // The sound before any PROP.
    must_fail_then_go_on("sound before PROP", raw_dff(1000, &[data.clone()]));
}

/// A `.dsf` is parsed by GStreamer's demuxer, not by this crate: garbage after its first four
/// bytes must still end in a failed track within the time limit.
#[test]
fn a_dsf_with_a_garbage_header_fails_the_track() {
    barrier();
    let mut junk = b"DSD ".to_vec();
    junk.extend((0..200u32).map(|i| (i * 37 + 11) as u8));
    must_fail_then_go_on("garbage dsf", junk);
    let mut huge = b"DSD ".to_vec();
    huge.extend(u64::MAX.to_le_bytes());
    huge.extend([0xFF; 100]);
    must_fail_then_go_on("dsf of ones", huge);
}
