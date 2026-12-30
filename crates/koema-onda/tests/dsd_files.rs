mod common;

use common::{formats::*, *};
use koema_onda::{
    cue,
    opener::Opener,
    player::{Event, Player},
    probe, scan,
    track::Track,
};

/// Half a second of DSD64, in each of the two files Onda reads, each with its own tags.
fn dsd_folder() -> (tempfile::TempDir, [std::path::PathBuf; 2]) {
    let dir = temp();
    let bits = dsd_bits(2, 2_822_400 / 16, 7);
    let dsf = path_in(&dir, "a.dsf");
    write_dsf(&dsf, &bits, 2_822_400, true);
    tag_dsf(&dsf, "Farol de Papel", "Marina Calado", "Maré Mansa");
    let dff = path_in(&dir, "b.DFF");
    write_dff(&dff, &bits, 2_822_400);
    tag_dff(&dff, "Cais de Vidro", "Maria Exemplo");
    (dir, [dsf, dff])
}

#[test]
fn a_folder_lists_the_dsd_files_with_what_they_say_of_themselves() {
    setup();
    let (dir, files) = dsd_folder();
    let found = scan::scan(&[dir.path().to_owned()]);
    assert_eq!(found.files, files, "{:?}", found.left_out);
    let cache = dir.path().join("cache");
    let tracks: Vec<Track> = found
        .files
        .iter()
        .map(|file| {
            let mut track = Track::from_path(file);
            probe::fill(&mut track, &cache);
            assert_eq!(track.problem, None);
            // the .dsf fills its last block of each channel: the length GStreamer says counts it
            let length = track.duration.expect("the length");
            assert!(length.abs_diff(500_000_000) < 20_000_000, "{length}");
            track
        })
        .collect();
    let tagged = &tracks[0];
    assert_eq!(
        (
            tagged.title.as_str(),
            tagged.artist.as_str(),
            tagged.album.as_str()
        ),
        ("Farol de Papel", "Marina Calado", "Maré Mansa")
    );
    assert_eq!(
        (tracks[1].title.as_str(), tracks[1].artist.as_str()),
        ("Cais de Vidro", "Maria Exemplo")
    );
}

#[test]
fn the_shared_mode_plays_dsd_files_converted() {
    setup();
    let (_dir, files) = dsd_folder();
    for file in files {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let (sink, capture) = sink();
                let player = Player::new(sink).unwrap();
                let ended = std::rc::Rc::new(std::cell::Cell::new(false));
                let into = ended.clone();
                player.connect(move |event| {
                    if matches!(event, Event::Ended) {
                        into.set(true);
                    }
                });
                player.append(vec![Track::from_path(&file)]);
                player.play();
                wait(&context, 20, "the end of the file", || ended.get());
                assert!(player.tracks()[0].problem.is_none(), "{}", file.display());
                // half a second at the rate of the test's sink
                assert!(capture.frames() > RATE as usize * 4 / 10, "{}", capture.frames());
            })
            .unwrap();
    }
}

#[test]
fn a_dsd_file_that_does_not_read_stays_in_the_list_and_says_why() {
    setup();
    let dir = temp();
    let broken = path_in(&dir, "broken.dsf");
    std::fs::write(&broken, b"DSD only words").unwrap();
    let found = scan::scan(&[dir.path().to_owned()]);
    assert_eq!(found.files, [broken.clone()]);
    let mut track = Track::from_path(&broken);
    probe::fill(&mut track, &dir.path().join("cache"));
    assert!(track.problem.is_some());
    assert_eq!(
        koema_onda::failure::diagnose(&broken).sentence(),
        "Não foi possível abrir o arquivo."
    );
}

/// A sheet of one song over `name`, in a folder that holds `files` (empty ones: a sheet only looks
/// at names).
fn sheet_over(name: &str, files: &[&str]) -> Result<Vec<String>, String> {
    let dir = temp();
    for file in files {
        std::fs::write(dir.path().join(file), b"").unwrap();
    }
    let sheet = path_in(&dir, "disco.cue");
    let text = format!("FILE \"{name}\" WAVE\n TRACK 01 AUDIO\n  INDEX 01 00:00:00\n");
    std::fs::write(&sheet, text).unwrap();
    cue::open(&sheet)
        .map(|opened| {
            let named = |file: &std::path::PathBuf| file.file_name().unwrap().to_string_lossy().into_owned();
            opened.files.iter().map(named).collect()
        })
        .map_err(|problem| problem.sentence())
}

#[test]
fn a_sheet_over_a_dsd_file_is_refused_with_what_is_true() {
    setup();
    for name in ["x.dsf", "x.DFF"] {
        assert_eq!(
            sheet_over(name, &[name]),
            Err(format!(
                "o arquivo {name} é DSD, e o Onda não toca trechos de um arquivo DSD: \
                 abra o próprio arquivo para ouvi-lo inteiro"
            ))
        );
    }
}

#[test]
fn a_dsd_file_beside_another_of_the_same_name_changes_nothing_for_a_sheet() {
    setup();
    let flac = Ok(vec!["x.flac".to_owned()]);
    assert_eq!(sheet_over("x.wav", &["x.flac", "x.dsf"]), flac);
    assert_eq!(sheet_over("x.dsf", &["x.flac", "x.dsf"]), flac);
}

#[test]
fn a_folder_opened_puts_the_dsd_files_in_the_list_and_says_why_a_sheet_over_one_was_left_out() {
    setup();
    let (dir, [dsf, dff]) = dsd_folder();
    let broken = path_in(&dir, "c.dsf");
    std::fs::write(&broken, b"DSD only words").unwrap();
    let sheet = "FILE \"a.dsf\" WAVE\n TRACK 01 AUDIO\n  INDEX 01 00:00:00\n";
    std::fs::write(path_in(&dir, "disco.cue"), sheet).unwrap();
    let cache = temp();
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let (sink, _capture) = sink();
            let player = Player::new(sink).unwrap();
            let opener = Opener::new(&player, cache.path(), |_| {});
            let opened = open(&opener, &[dir.path().to_owned()]);
            assert!(opened.said.contains("o arquivo a.dsf é DSD"), "{:?}", opened.said);
            wait(&context, 20, "every file is read", || {
                player.tracks().iter().all(|track| track.read)
            });
            let tracks = player.tracks();
            let paths: Vec<_> = tracks.iter().map(|track| track.path.clone()).collect();
            assert_eq!(paths, [dsf, dff, broken]);
            let failed: Vec<bool> = tracks.iter().map(|track| track.problem.is_some()).collect();
            assert_eq!(failed, [false, false, true]);
        })
        .unwrap();
}
