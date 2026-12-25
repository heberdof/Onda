mod common;
use common::*;
use onda_exclusivo::*;

fn started(events: &[Event]) -> (Agreement, Guarantee) {
    events
        .iter()
        .find_map(|e| match e {
            Event::TrackStarted {
                agreement, guarantee, ..
            } => Some((*agreement, *guarantee)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{events:?}"))
}

/// The same 24 bits in the other layout are not a refusal and not a change: no zero fill, still
/// "Bit a bit". The device is the fake one (the file device takes any layout, so it cannot be held
/// to one).
#[test]
fn the_same_bits_in_another_layout_are_played_as_they_are() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let values = pattern(24, 2, 8000, 31);
    let flac = dir.path().join("a.flac"); // the decoder hands 24 in 32
    encode(&flac, &values, 24, 48000, 2, "flacenc");
    let wav = dir.path().join("a.wav"); // the decoder hands 24 packed in 3 bytes
    write_wav(&wav, &values, 24, 48000, 2);
    for (file, device) in [
        (&flac, Sample::S24),
        (&wav, Sample::S24In32),
        (&flac, Sample::S24In32),
        (&wav, Sample::S24),
    ] {
        let fake = Fake::new(caps(&[device], &[48000], &[2]));
        let state = fake.state.clone();
        let events = play(fake, std::slice::from_ref(file));
        let (agreement, guarantee) = started(&events);
        assert_eq!(guarantee, Guarantee::BitPerfect);
        assert_eq!((agreement.device.sample, agreement.zero_fill_bits), (device, 0));
        assert_same(
            &values,
            &from_bytes(&state.lock().unwrap().received[0], device),
            "another layout",
        );
    }
    // A device with 16 bits only still refuses 24 bits.
    let events = play(Fake::new(caps(&[Sample::S16], &[48000], &[2])), &[wav]);
    assert!(events.iter().any(|e| matches!(e, Event::Refused { .. })));
    print_totals("layouts");
}

/// Big endian integers (AIFF) are turned to the device's order and keep every value.
#[test]
fn big_endian_aiff_keeps_every_value() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    for bits in [16, 24, 32] {
        for ch in [1, 2] {
            let values = pattern(bits, ch, 6000, 41 + bits as u64);
            let path = dir.path().join("a.aiff");
            write_aiff(&path, &values, bits, 44100, ch);
            let (device, outs) = numbered(1);
            let events = play(device, &[path]);
            let (agreement, guarantee) = started(&events);
            assert_eq!(guarantee, Guarantee::BitPerfect, "aiff {bits}");
            let got = from_bytes(&std::fs::read(&outs[0]).unwrap(), agreement.device.sample);
            assert_same(&values, &got, &format!("aiff {bits} bits {ch} ch"));
        }
    }
    // 8 bits stay refused, and the message says so.
    let path = dir.path().join("e.aiff");
    write_aiff(&path, &pattern(8, 2, 100, 1), 8, 44100, 2);
    let events = play(Fake::new(caps(&[Sample::S16], &[44100], &[2])), &[path]);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::TrackFailed { error, .. } if error.contains("8-bit"))),
        "{events:?}"
    );
    print_totals("aiff");
}

/// "Bit a bit" fails closed: only what is known to lose nothing gets it.
#[test]
fn only_what_is_known_lossless_is_bit_perfect() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let values = pattern(16, 2, 44100, 51);
    let lossy: Vec<i32> = values.iter().map(|v| v / 2).collect();
    let mut seen = Vec::new();
    for (ext, chain, want) in [
        ("wv", "wavpackenc", Guarantee::BitPerfect),
        ("hybrid.wv", "wavpackenc bitrate=64000", Guarantee::Direct),
        ("ogg", "vorbisenc ! oggmux", Guarantee::Direct),
        ("m4a", "avenc_aac ! mp4mux", Guarantee::Direct),
        ("mp3", "lamemp3enc", Guarantee::Direct),
    ] {
        let path = dir.path().join(format!("w.{ext}"));
        encode_lossy(&path, if ext == "wv" { &values } else { &lossy }, 44100, 2, chain);
        let (device, _) = numbered(1);
        let (_, g) = started(&play(device, &[path]));
        seen.push((ext, g));
        assert_eq!(g, want, "{ext}");
    }
    eprintln!("GUARANTEES {seen:?}");
}
