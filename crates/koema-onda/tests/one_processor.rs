//! On one processor alone, as in a small computer or a busy one, what a file has wrong is told for what it is, and at
//! once. It comes while GStreamer still opens the file, and used to be lost, or to hold the thread that opens for good.
//! (Alone in its program: the threads of GStreamer stay on the processor of the thread that starts them.)

#[path = "common/alone.rs"]
mod alone;
mod common;
#[path = "common/hostile.rs"]
#[allow(dead_code, reason = "only the film is used")]
mod hostile;

use std::{
    path::PathBuf,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use alone::{guard, stay_on_one_processor};
use common::*;
use hostile::film;
use koema_onda::{failure::Failure, failure::diagnose, player::Player, probe::probe, track::Track};

/// Songs and videos cut in the middle, or of which nothing is left but the first bytes, or whose bytes after them are
/// others. A FLAC is told right without any wait too: it is here to stay so.
fn damaged(dir: &tempfile::TempDir) -> Vec<PathBuf> {
    let mut whole = Vec::new();
    for format in FORMATS {
        let path = path_in(dir, &format!("som.{}", format.extension));
        make_tone(&path, *format, 2.0, 440, "");
        whole.push(path);
    }
    for format in VIDEO_FORMATS {
        let path = path_in(dir, &format!("filme.{}", format.extension));
        make_video(&path, *format, 1.0, true);
        whole.push(path);
    }
    let mut damaged = Vec::new();
    for path in whole {
        let (bytes, name) = (
            std::fs::read(&path).unwrap(),
            path.file_name().unwrap().to_string_lossy(),
        );
        let mut others = bytes.clone();
        for (at, byte) in others.iter_mut().enumerate().skip(256) {
            *byte = (at * 31 % 251) as u8 ^ 0x5a;
        }
        // cut in the middle, the other formats play to the cut
        let ends = ["ogg", "m4a", "mp4", "ogv", "mov"]
            .iter()
            .any(|kind| name.ends_with(kind));
        let half = if ends { bytes.len() / 2 } else { 0 };
        for (how, bytes) in [
            ("cortado", &bytes[..64]),
            ("metade", &bytes[..half]),
            ("trocado", &others[..]),
        ] {
            if bytes.is_empty() {
                continue;
            }
            let bad = path_in(dir, &format!("{how}-{name}"));
            std::fs::write(&bad, bytes).unwrap();
            damaged.push(bad);
        }
    }
    // a WAV plays whatever is left, and whatever bytes it has; the others are told to be no media at all, and always so
    damaged.retain(|path| {
        path.extension().is_none_or(|kind| kind != "ts" && kind != "wav")
            && !path.ends_with("trocado-som.mp3")
    });
    damaged
}

#[test]
fn what_a_file_has_wrong_is_told_at_once_on_one_processor() {
    stay_on_one_processor();
    setup();
    let dir = temp();
    let pointing = path_in(&dir, "daqui.mov");
    std::fs::write(&pointing, film("appsrc://")).unwrap();
    // only the beginning of a song
    let cut = path_in(&dir, "cortada.m4a");
    let alac = FORMATS.iter().find(|format| format.extension == "m4a").unwrap();
    make_tone(&cut, *alac, 2.0, 440, "");
    let whole = std::fs::read(&cut).unwrap();
    std::fs::write(&cut, &whole[..whole.len() / 2]).unwrap();
    let mut files = vec![
        (pointing.clone(), Failure::Unsupported(None)),
        (cut, Failure::Damaged),
    ];
    files.extend(damaged(&dir).into_iter().map(|path| (path, Failure::Damaged)));
    // only now: making the files takes its time
    let answers = guard();
    for round in 0..10 {
        for (path, wrong) in &files {
            let start = Instant::now();
            assert!(probe(path).is_err(), "{path:?} plays");
            assert!(onda_exclusivo::Decoder::open(path).is_err());
            assert_eq!(diagnose(path), *wrong, "round {round}: {path:?}");
            let took = start.elapsed();
            assert!(took < Duration::from_secs(5), "round {round}: {path:?} {took:?}");
            answers.fetch_add(1, Ordering::Relaxed);
        }
    }

    // played by the window, whose thread is the one that opens: it is never held, and the song says what it has
    let context = glib::MainContext::default();
    let player = Player::new(sink().0).unwrap();
    for _ in 0..20 {
        player.clear();
        player.append(vec![Track::from_path(&pointing)]);
        player.play_index(0);
        wait(&context, 5, "the song says what it has", || {
            player.tracks()[0].problem.is_some()
        });
        answers.fetch_add(1, Ordering::Relaxed);
    }

    // a file with nothing wrong waits for nothing: its sound comes at once
    let good = path_in(&dir, "inteira.m4a");
    std::fs::write(&good, &whole).unwrap();
    for round in 0..10 {
        player.clear();
        player.append(vec![Track::from_path(&good)]);
        let start = Instant::now();
        player.play_index(0);
        wait(&context, 10, "the song is heard", || {
            player.position().is_some_and(|at| at > 0)
        });
        let took = start.elapsed();
        assert!(took < Duration::from_secs(2), "round {round}: {took:?}");
        answers.fetch_add(1, Ordering::Relaxed);
    }

    // the song after this one, given to GStreamer while this one ends: it is a thread of its own that opens it there
    let short = path_in(&dir, "curta.wav");
    write_wav(&short, 44100, &[300; 4410]);
    let half = path_in(&dir, "cortada.m4a");
    let (film, empty, junk) = (
        path_in(&dir, "daqui.m4a"),
        path_in(&dir, "vazia.mp3"),
        path_in(&dir, "lixo.mp3"),
    );
    std::fs::copy(&pointing, &film).unwrap();
    std::fs::write(&empty, "").unwrap();
    std::fs::write(&junk, "isto nao e som").unwrap();
    for round in 0..20 {
        let next = [&film, &half, &empty, &junk][round % 4];
        player.clear();
        player.append(vec![
            Track::from_path(&short),
            Track::from_path(next),
            Track::from_path(&good),
        ]);
        let start = Instant::now();
        player.play_index(0);
        wait(&context, 10, "the song after it is heard", || {
            player.current() == Some(2) && player.position().is_some_and(|at| at > 0)
        });
        assert!(player.tracks()[1].problem.is_some(), "round {round}: {next:?}");
        player.clear();
        let took = start.elapsed();
        assert!(took < Duration::from_secs(5), "round {round}: {next:?} {took:?}");
        answers.fetch_add(1, Ordering::Relaxed);
    }
}
