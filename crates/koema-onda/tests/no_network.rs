//! Onda asks nothing of the network, whatever a list or a file that says it is a song names. A server of the
//! test, on this machine only, waits for the request that must not come.

mod common;
#[path = "common/hostile.rs"]
mod hostile;

use std::{
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::Mutex,
    time::Duration,
};

use common::*;
use gstreamer::{self as gst, prelude::*};
use hostile::*;
use koema_onda::{failure::Failure, opener::Opener, player::Player, track::Track};

/// What was opened last, for the watch over the whole test.
static OPENED: Mutex<String> = Mutex::new(String::new());

/// What became of the files that were opened, read and played.
struct Opened {
    /// What reached the server, and the sockets seen.
    asked: Vec<String>,
    tracks: Vec<Track>,
    /// How much sound was played.
    frames: usize,
}

/// Opens files with these texts, where `ADDRESS` is the server's and `FOLDER` the folder of the files; a text
/// `FILM x` is a QuickTime film that only points at x.
fn open(files: &[(&str, &str)]) -> Opened {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let address = format!("http://{}", server.local_addr().unwrap());
    let mut asked = Vec::new();
    let before = sockets();
    assert!(before > 0, "the server of the test is seen");
    *OPENED.lock().unwrap() = files.iter().map(|(name, _)| format!("{name} ")).collect();
    let context = glib::MainContext::new();
    let (tracks, frames) = context
        .with_thread_default(|| {
            let (sink, sound) = sink();
            let player = Player::new(sink).unwrap();
            let dir = temp();
            let opener = Opener::new(&player, &path_in(&dir, "cache"), |_| {});
            write_wav(&path_in(&dir, "som.wav"), 44_100, &[900; 88_200]);
            let pipe = std::process::Command::new("mkfifo")
                .arg(path_in(&dir, "cano"))
                .status();
            assert!(pipe.unwrap().success());
            let folder = format!("file://{}", dir.path().display());
            let paths: Vec<PathBuf> = files
                .iter()
                .map(|(name, text)| {
                    let path = path_in(&dir, name);
                    let text = text.replace("ADDRESS", &address).replace("FOLDER", &folder);
                    let bytes = text.strip_prefix("FILM ").map_or(text.clone().into_bytes(), film);
                    std::fs::write(&path, bytes).unwrap();
                    path
                })
                .collect();
            common::open(&opener, &paths);
            player.play();
            let start = std::time::Instant::now();
            // long enough for a request, and then until each file is marked
            let marked = || {
                player
                    .tracks()
                    .iter()
                    .all(|track| track.read && track.failure.is_some())
            };
            while start.elapsed() < Duration::from_secs(4)
                || (!marked() && start.elapsed() < Duration::from_secs(60))
            {
                pump(&context, 100);
                if sockets() > before {
                    asked.push("a socket".to_owned());
                }
                while let Ok((mut socket, _)) = server.accept() {
                    let mut line = [0; 200];
                    socket.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
                    let read = socket.read(&mut line).unwrap_or(0);
                    let text = String::from_utf8_lossy(&line[..read]);
                    asked.push(text.lines().next().unwrap_or("").to_owned());
                }
            }
            (player.tracks().to_vec(), sound.frames())
        })
        .unwrap();
    Opened {
        asked,
        tracks,
        frames,
    }
}

/// What Onda must not have: sources of the network, or of a channel already open, and what plays streams.
const FAR: &[&str] = &[
    "fdsrc",
    "dataurisrc",
    "souphttpsrc",
    "curlhttpsrc",
    "neonhttpsrc",
    "giosrc",
    "rtspsrc",
    "sdpsrc",
    "rtpsrc",
    "udpsrc",
    "rtmpsrc",
    "rtmp2src",
    "tcpclientsrc",
    "tcpserversrc",
    "socketsrc",
    "srtsrc",
    "srtclientsrc",
    "srtserversrc",
    "ristsrc",
    "rfbsrc",
    "webrtcbin",
    "sdpdemux",
    "hlsdemux",
    "hlsdemux2",
    "dashdemux",
    "dashdemux2",
    "mssdemux",
    "mssdemux2",
];

/// Nothing in the registry opens anything but a file, or takes what the program hands over itself.
fn nothing_reaches_out() {
    for name in FAR {
        assert!(gst::ElementFactory::find(name).is_none(), "{name}");
    }
    for feature in gst::Registry::get().features(gst::ElementFactory::static_type()) {
        let factory = feature.downcast::<gst::ElementFactory>().unwrap();
        if factory.uri_type() == gst::URIType::Src {
            for kind in factory.uri_protocols() {
                assert!(
                    ["file", "appsrc"].contains(&kind.as_str()),
                    "{} opens {kind}",
                    factory.name()
                );
            }
        }
    }
}

#[test]
fn nothing_that_is_opened_makes_a_request() {
    setup();
    // a window that stopped answering fails here, instead of holding the test for good: its thread may be stuck
    // even after an `assert` failed, so there is no way out but this one, and no message but one written past
    // the capture of the test
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(240));
        let opened = OPENED.lock().unwrap();
        let _ = writeln!(
            std::io::stderr(),
            "stopped answering, or did not end, at: {opened}"
        );
        std::process::abort();
    });
    gst::init().unwrap();
    let has = |name: &&&str| gst::ElementFactory::find(name).is_some();
    let had: Vec<_> = FAR.iter().filter(has).collect();
    // what is not here is not proved here: say it, so that a pass with nothing to see is not taken for one
    let missing: Vec<_> = FAR.iter().filter(|name| !had.contains(name)).collect();
    // (not by `println!`, which is hidden when the test passes)
    writeln!(std::io::stderr(), "not installed, so not checked: {missing:?}").unwrap();
    onda_exclusivo::init().unwrap();
    nothing_reaches_out();
    let source = |uri: &str| gst::Element::make_from_uri(gst::URIType::Src, uri, None);
    for kind in [
        "http", "https", "icy", "rtsp", "rtp", "udp", "tcp", "rtmp", "srt", "rist", "mms", "ftp", "smb",
    ] {
        assert!(source(&format!("{kind}://127.0.0.1:1/a.mp3")).is_err(), "{kind}");
    }
    assert!(source("file:///tmp/a.mp3").is_ok());

    let list = "#EXTM3U\n#EXTINF:3,Radio\nADDRESS/a.mp3\nADDRESS/b.m3u\n";
    assert_eq!(open(&[("lista.m3u", list), ("fluxo.m3u8", HLS)]).asked, [""; 0]);
    // a song by its name, and by what is in it something that is elsewhere
    for song in [
        ("lista.mp3", list),
        ("hls.mp3", HLS),
        ("dash.mp4", DASH),
        ("smooth.wma", SMOOTH),
        ("sdp.mp3", SDP),
        ("asx.wma", ASX),
        ("filme.mov", "FILM ADDRESS/film.mov"),
        // itself, which must end; and a channel that Onda has open
        ("ele-mesmo.mov", "FILM FOLDER/ele-mesmo.mov"),
        ("canal.mov", "FILM fd://5"),
        ("programa.mov", "FILM appsrc://"),
        // a pipe that nobody writes to, which would stop the window for good; and another song, which is here
        ("cano.mov", "FILM FOLDER/cano"),
        ("daqui.mov", "FILM FOLDER/som.wav"),
    ] {
        let opened = open(&[song]);
        assert_eq!(opened.asked, [""; 0], "{}", song.0);
        let track = &opened.tracks[0];
        assert!(
            track.read && track.failure.is_some(),
            "{} is marked: it does not play",
            song.0
        );
        assert_eq!(opened.frames, 0, "{}", song.0);
        if song.1.starts_with("FILM") {
            assert_eq!(track.failure, Some(Failure::Unsupported(None)), "{}", song.0);
        }
    }
    // what was loaded to read and play them brought none of it back
    nothing_reaches_out();
}

/// Only a film with nothing of its own is refused for pointing elsewhere.
#[test]
fn a_film_that_points_at_another_and_has_its_own_sound_opens() {
    setup();
    let dir = temp();
    let path = path_in(&dir, "ambos.m4a");
    let alac = FORMATS.iter().find(|format| format.extension == "m4a").unwrap();
    make_tone(&path, *alac, 2.0, 440, "");
    // where it points goes to the end of its index, which is at the end of the file
    let mut film_with_sound = std::fs::read(&path).unwrap();
    let points = &film("http://127.0.0.1:9/som.wav")[8..];
    let index = film_with_sound
        .windows(4)
        .rposition(|four| four == b"moov")
        .unwrap()
        - 4;
    let size = (film_with_sound.len() - index + points.len()) as u32;
    film_with_sound[index..index + 4].copy_from_slice(&size.to_be_bytes());
    film_with_sound.extend_from_slice(points);
    std::fs::write(&path, film_with_sound).unwrap();
    let read = koema_onda::probe::probe(&path).unwrap();
    assert!(read.duration.is_some_and(|length| length >= 2_000_000_000));
}
