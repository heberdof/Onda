mod common;
mod dsdfiles;
use common::*;
use onda_exclusivo::*;

/// A device that takes only PCM, at every rate, must not be handed a DSD file as sound: DSD is
/// never decoded to PCM here.
#[test]
fn a_device_that_takes_only_pcm_refuses_a_dsf_and_a_dff() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let every_rate = [
        8000, 11025, 16000, 22050, 32000, 44100, 48000, 88200, 96000, 176400, 192000, 352800, 384000, 705600,
        1411200, 2822400, 5644800,
    ];
    let device = caps(
        &[Sample::S16, Sample::S24, Sample::S24In32, Sample::S32],
        &every_rate,
        &[1, 2],
    );
    for (name, channels) in [("a.dsf", 2), ("b.dsf", 1), ("a.dff", 2), ("b.dff", 1)] {
        let path = dir.path().join(name);
        let sound = dsdfiles::bits(channels, 9000, 1);
        if name.ends_with("dsf") {
            dsdfiles::write_dsf(&path, &sound, 2822400, true);
        } else {
            dsdfiles::write_dff(&path, &sound, 2822400, false);
        }
        let fake = Fake::new(device.clone());
        let state = fake.state.clone();
        let events = play(fake, &[path]);
        let s = state.lock().unwrap();
        assert!(
            s.opens.is_empty() && s.frames == 0,
            "{name}: a PCM device was opened for DSD: {:?} {events:?}",
            s.opens
        );
        let refusal = events
            .iter()
            .find_map(|e| match e {
                Event::Refused { refusal, .. } => Some(refusal.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{name}: no refusal in {events:?}"));
        assert_eq!(refusal.reason, RefusalReason::Dsd);
        assert_eq!(refusal.file.sample, Sample::Dsd1);
        assert_eq!(refusal.file.rate, 2822400);
        assert_eq!(refusal.file.channels, channels as u32);
        assert_eq!(refusal.device, device, "the answer says what the device accepts");
    }
}

/// The decoder of the crate itself does not take a DSD file either, however it is asked.
#[test]
fn the_pcm_decoder_never_opens_a_dsd_file() {
    barrier();
    let dir = tempfile::tempdir().unwrap();
    let sound = dsdfiles::bits(2, 9000, 2);
    let dsf = dir.path().join("x.dsf");
    let dff = dir.path().join("x.dff");
    dsdfiles::write_dsf(&dsf, &sound, 2822400, true);
    dsdfiles::write_dff(&dff, &sound, 2822400, false);
    // Whatever the name: it is the start of the file that says it is DSD.
    let renamed = dir.path().join("x.flac");
    std::fs::copy(&dsf, &renamed).unwrap();
    for p in [&dsf, &dff, &renamed] {
        assert!(Decoder::open(p).is_err(), "{p:?} was opened as PCM");
        assert!(decoder_elements(p).is_err());
    }
}

/// `negotiate`, the agreement for PCM, refuses a DSD file too: it is never a PCM format.
#[test]
fn the_pcm_agreement_refuses_dsd() {
    let file = FileFormat {
        sample: Sample::Dsd1,
        rate: 2822400,
        channels: 2,
    };
    let device = caps(&[Sample::S24, Sample::S32], &[44100, 88200, 176400, 352800], &[2]);
    let r = negotiate(file, &device, true).unwrap_err();
    assert_eq!(r.reason, RefusalReason::Dsd);
}
