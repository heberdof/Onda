//! A file whose reader is quicker than `decodebin`: the reader of AIFF gives its first sound before
//! `decodebin` has got its pad ready. The thread of `decodebin` is held at exactly that point, by what it
//! says to the log of GStreamer there.

mod common;

use common::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use onda_exclusivo::{Decoder, Player, hold_early_sound};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once};
use std::time::{Duration, Instant};

/// How many times `decodebin` was held.
static HELD: AtomicUsize = AtomicUsize::new(0);

/// Holds `decodebin` every time it is about to get the pad of an AIFF reader ready, for long enough for
/// the reader to run ahead. One test at a time: what holds it is the log of the whole process.
fn hold_decodebin() -> MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    static LISTEN: Once = Once::new();
    let turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    barrier();
    LISTEN.call_once(|| {
        gst::init().unwrap();
        gst::log::remove_default_log_function();
        gst::log::set_threshold_from_string("decodebin:5", true);
        gst::log::add_log_function(move |_, _, _, function, _, _, message| {
            if function == "expose_pad" && message.get().is_some_and(|m| m.starts_with("pad aiffparse")) {
                HELD.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(100));
            }
        });
    });
    HELD.store(0, Ordering::SeqCst);
    turn
}

#[test]
fn a_reader_that_runs_ahead_of_decodebin_is_waited_for() {
    let _turn = hold_decodebin();
    let dir = tempfile::tempdir().unwrap();
    for (n, (bits, rate)) in [(16, 44100), (24, 96000)].into_iter().enumerate() {
        let values = pattern(bits, 2, 24000, 40 + n as u64);
        let path = dir.path().join("a.aiff");
        write_aiff(&path, &values, bits, rate, 2);
        let mut decoder = Decoder::open(&path).unwrap_or_else(|why| panic!("{bits} bits: {why}"));
        assert_eq!(HELD.load(Ordering::SeqCst), n + 1, "decodebin was not held");
        assert!(decoder.lossless());
        let mut bytes = Vec::new();
        while let Some(chunk) = decoder.next_chunk().unwrap() {
            bytes.extend(chunk);
        }
        let what = format!("{bits} bits");
        assert_same(&values, &from_bytes(&bytes, sample_for(bits)), &what);
    }
}

/// The reader of the tags of an MP3 may give anything: its sound has to be looked at before there is a pad
/// to wait for.
#[test]
fn a_reader_that_may_give_anything_is_not_waited_for() {
    barrier();
    gst::init().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.mp3");
    let made = gst::parse::launch(&format!(
        "audiotestsrc num-buffers=20 ! lamemp3enc ! id3v2mux ! filesink location=\"{}\"",
        path.display()
    ))
    .unwrap();
    made.set_state(gst::State::Playing).unwrap();
    let ends = [gst::MessageType::Eos, gst::MessageType::Error];
    let end = made
        .bus()
        .unwrap()
        .timed_pop_filtered(gst::ClockTime::from_seconds(20), &ends);
    assert_eq!(end.map(|m| m.type_()), Some(gst::MessageType::Eos));
    made.set_state(gst::State::Null).unwrap();
    let mut decoder = Decoder::open(&path).unwrap();
    assert!(!decoder.lossless());
    assert!(decoder.next_chunk().unwrap().is_some());
}

/// The end of the file, given as early as the first sound would be, waits for the pad too: a file with no
/// sound is refused at once.
#[test]
fn a_file_with_no_sound_is_refused_at_once() {
    let _turn = hold_decodebin();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.aiff");
    write_aiff(&path, &[], 16, 44100, 2);
    let asked = Instant::now();
    assert_eq!(Decoder::open(&path).err().unwrap(), "no sound in the file");
    assert_eq!(HELD.load(Ordering::SeqCst), 1, "decodebin was not held");
    assert!(asked.elapsed() < Duration::from_secs(5), "{:?}", asked.elapsed());
}

/// A file that opens and is refused for what it is (8 bits) is let go of.
#[test]
fn a_refused_file_is_not_kept_open() {
    let _turn = hold_decodebin();
    let dir = tempfile::tempdir().unwrap();
    let values = pattern(8, 2, 240_000, 3);
    let (aiff, wav) = (dir.path().join("a.aiff"), dir.path().join("a.wav"));
    write_aiff(&aiff, &values, 8, 44100, 2);
    write_wav(&wav, &values, 8, 44100, 2);
    for path in [&aiff, &wav] {
        assert!(Decoder::open(path).is_err());
        let open = std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|file| std::fs::read_link(file.unwrap().path()).ok())
            .filter(|file| file == path)
            .count();
        assert_eq!(open, 0, "{path:?} is still open");
    }
}

/// Closing the player while the first sound waits ends it: nobody is left waiting.
#[test]
fn a_player_closed_while_the_first_sound_waits_ends() {
    let _turn = hold_decodebin();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.aiff");
    write_aiff(&path, &pattern(16, 2, 24000, 5), 16, 44100, 2);
    let fake = Fake::new(caps(&[onda_exclusivo::Sample::S16], &[44100], &[2]));
    let player = Player::start(Box::new(fake), vec![path]);
    let asked = Instant::now();
    while HELD.load(Ordering::SeqCst) == 0 {
        assert!(asked.elapsed() < Duration::from_secs(5), "decodebin was not held");
        std::thread::sleep(Duration::from_millis(1));
    }
    let (tx, closed) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(player);
        tx.send(()).unwrap();
    });
    closed
        .recv_timeout(Duration::from_secs(5))
        .expect("the player is closed");
}

/// How many functions are called when `decodebin` gets a pad.
fn waiting_for_a_pad(decodebin: &gst::Element) -> u32 {
    use gst::glib::{gobject_ffi::*, translate::*};
    use std::ptr::null_mut;
    let object: *mut GObject = decodebin.upcast_ref::<gst::glib::Object>().to_glib_none().0;
    // GObject only counts the functions it blocks: they are let go of at once
    unsafe {
        let signal = g_signal_lookup(c"pad-added".as_ptr(), decodebin.type_().into_glib());
        let count = |act: unsafe extern "C" fn(_, _, _, _, _, _, _) -> _| {
            act(
                object,
                G_SIGNAL_MATCH_ID,
                signal,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        let blocked = count(g_signal_handlers_block_matched);
        assert_eq!(count(g_signal_handlers_unblock_matched), blocked);
        blocked
    }
}

/// A `playbin` keeps its `decodebin` from one track to the next: what waited for a track that is over
/// goes with it.
#[test]
fn nothing_is_kept_of_the_readers_of_the_tracks_before() {
    let _turn = hold_decodebin();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.aiff");
    write_aiff(&path, &pattern(16, 2, 4000, 6), 16, 44100, 2);
    let sink = gst::ElementFactory::make("fakesink").build().unwrap();
    let playbin = gst::ElementFactory::make("playbin")
        .property("audio-sink", &sink)
        .property("uri", format!("file://{}", path.display()))
        .build()
        .unwrap();
    hold_early_sound(&playbin);
    let pads: Arc<Mutex<Vec<_>>> = Arc::default();
    let seen = pads.clone();
    playbin.connect("deep-element-added", false, move |args| {
        let element = args[2].get::<gst::Element>().unwrap();
        if element.factory().is_some_and(|f| f.name() == "aiffparse") {
            let decodebin = element.parent().unwrap().downcast::<gst::Element>().unwrap();
            let pad = element.static_pad("src").unwrap().downgrade();
            seen.lock().unwrap().push((decodebin, pad));
        }
        None
    });
    let ends = [gst::MessageType::Eos, gst::MessageType::Error];
    let mut waiting = Vec::new();
    for _ in 0..3 {
        playbin.set_state(gst::State::Playing).unwrap();
        let end = playbin
            .bus()
            .unwrap()
            .timed_pop_filtered(gst::ClockTime::from_seconds(10), &ends);
        assert_eq!(end.map(|m| m.type_()), Some(gst::MessageType::Eos));
        waiting.push(waiting_for_a_pad(&pads.lock().unwrap()[0].0));
        playbin.set_state(gst::State::Ready).unwrap();
    }
    let pads = pads.lock().unwrap();
    assert!(
        pads.len() == 3 && pads.iter().all(|(bin, _)| *bin == pads[0].0),
        "one decodebin for the three tracks"
    );
    assert!(waiting.iter().all(|&n| n == waiting[0]), "{waiting:?}");
    // the last one stays in the `playbin` until another track takes its place
    let kept = pads[..2]
        .iter()
        .filter(|(_, pad)| pad.upgrade().is_some())
        .count();
    assert_eq!(kept, 0, "readers of tracks that are over");
    playbin.set_state(gst::State::Null).unwrap();
}
