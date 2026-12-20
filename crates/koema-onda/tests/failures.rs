//! A file that does not play is explained by what went wrong, in plain words, in the three languages:
//! files made by the test, one for each kind, and GStreamer's own sentence kept apart.

mod common;

use std::{os::unix::fs::PermissionsExt, path::Path};

use common::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use koema_onda::{
    failure::{self, Failure},
    probe,
    track::Track,
};

/// What `probe` says (GStreamer's sentence) and what `diagnose` makes of it.
fn read(path: &Path) -> (String, Failure) {
    let technical = probe::probe(path).expect_err("the file does not play");
    (technical, failure::diagnose(path))
}

fn compile_catalogues(into: &Path) {
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    for lang in ["en", "es"] {
        let dir = into.join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            std::process::Command::new("msgfmt")
                .arg("-o")
                .arg(dir.join("koema-onda.mo"))
                .arg(po.join(format!("{lang}.po")))
                .status()
                .unwrap()
                .success()
        );
    }
}

/// Lowers the rank of every decoder of FLAC to none, as on a computer that has none: GStreamer then
/// says that a decoder is missing. Only this process sees it.
fn remove_the_flac_decoders() -> Vec<String> {
    let mut removed = Vec::new();
    for feature in gst::Registry::get().features(gst::ElementFactory::static_type()) {
        let Ok(factory) = feature.downcast::<gst::ElementFactory>() else {
            continue;
        };
        let name = factory.name().to_string();
        if name == "flacdec" || name == "avdec_flac" {
            factory.set_rank(gst::Rank::NONE);
            removed.push(name);
        }
    }
    removed
}

#[test]
fn each_kind_of_failure_is_told_in_plain_words_in_three_languages() {
    setup();
    unsafe {
        std::env::set_var("LC_ALL", "pt_BR.utf8");
        std::env::set_var("LANGUAGE", "pt_BR");
    }
    koema_onda::i18n::init(&std::env::temp_dir().join("onda-no-catalogues"));
    let dir = temp();

    // not a sound or video file: a text that has the name of one
    let text = path_in(&dir, "carta.mp3");
    std::fs::write(&text, b"words, and nothing else, not sound").unwrap();
    let (technical, kind) = read(&text);
    assert_eq!(kind, Failure::NotMedia, "GStreamer said: {technical}");
    assert_eq!(kind.sentence(), "Não é um arquivo de som nem de vídeo.");

    // prose of some size is no sound either (GStreamer may say another thing of a longer text)
    let prose = path_in(&dir, "diario.flac");
    std::fs::write(&prose, "O dia amanheceu devagar. ".repeat(160)).unwrap();
    let (technical, kind) = read(&prose);
    assert_eq!(kind, Failure::NotMedia, "GStreamer said: {technical}");
    let prose_mp3 = path_in(&dir, "diario.mp3");
    std::fs::write(
        &prose_mp3,
        "Maria foi à feira e voltou com laranjas. ".repeat(100),
    )
    .unwrap();
    assert_eq!(read(&prose_mp3).1, Failure::NotMedia);

    // the file cannot be read: it is gone, it is a folder, or the person may not open it
    let gone = path_in(&dir, "apagada.flac");
    assert_eq!(failure::diagnose(&gone), Failure::Unreadable);
    assert_eq!(
        failure::diagnose(dir.path()),
        Failure::Unreadable,
        "a folder is no file"
    );
    let locked = path_in(&dir, "trancada.wav");
    write_wav(&locked, 44100, &[500; 4000]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(
        std::fs::File::open(&locked).is_err(),
        "this test does not run as a user that may open anything"
    );
    let (_, kind) = read(&locked);
    assert_eq!(kind, Failure::Unreadable);
    assert_eq!(kind.sentence(), "Não foi possível ler o arquivo.");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();

    // damaged: the name and the first bytes say FLAC, what follows is not; and a file with nothing in it
    let broken = path_in(&dir, "quebrada.flac");
    let mut bytes = b"fLaC".to_vec();
    bytes.extend((0..4000u32).map(|n| (n.wrapping_mul(2654435761) >> 13) as u8));
    std::fs::write(&broken, bytes).unwrap();
    let (technical, kind) = read(&broken);
    assert_eq!(kind, Failure::Damaged, "GStreamer said: {technical}");
    assert_eq!(kind.sentence(), "O arquivo está danificado ou incompleto.");
    let empty = path_in(&dir, "vazia.ogg");
    std::fs::write(&empty, b"").unwrap();
    assert_eq!(failure::diagnose(&empty), Failure::Damaged);
    // a good file that failed while it played (the player says only a sentence): nothing is claimed of it
    // that is not known, because the sink could be what failed
    let cut = path_in(&dir, "cortada.wav");
    write_wav(&cut, 44100, &[500; 4000]);
    assert_eq!(failure::at_playback(&cut), Failure::Other);
    // but the same fault in the file, found when it is read again, is told
    assert_eq!(failure::at_playback(&broken), Failure::Damaged);
    assert_eq!(failure::at_playback(&text), Failure::NotMedia);
    std::fs::remove_file(&cut).unwrap();
    assert_eq!(
        failure::at_playback(&cut),
        Failure::Unreadable,
        "it went away while it played"
    );

    // the technical sentence is GStreamer's, kept as it is, and none of the plain words is it
    let (technical, _) = read(&text);
    assert!(!technical.is_empty());
    for kind in [
        Failure::NotMedia,
        Failure::Unsupported(Some("FLAC".into())),
        Failure::Unsupported(None),
        Failure::Unreadable,
        Failure::Damaged,
        Failure::Other,
    ] {
        assert!(
            !kind.sentence().contains("stream") && !kind.sentence().contains("GStreamer"),
            "{kind:?}: {}",
            kind.sentence()
        );
    }
    // the track keeps both: the sentence of GStreamer, and the kind that the window says
    let mut track = Track::from_path(&text);
    probe::fill(&mut track, &dir.path().join("cache"));
    assert_eq!(track.problem.as_deref(), Some(technical.as_str()));
    assert_eq!(
        failure::of(&track),
        Some(Failure::Other),
        "not looked into yet: nothing more than 'could not open' is claimed"
    );
    track.failure = Some(failure::diagnose(&text));
    assert_eq!(failure::of(&track), Some(Failure::NotMedia));
    track.problem = None;
    assert_eq!(failure::of(&track), None, "a track that plays has no failure");

    // a format this computer cannot decode: a real FLAC file, with the decoders of FLAC taken away
    let flac = path_in(&dir, "boa.flac");
    make_tone(&flac, FORMATS[0], 0.3, 440, "title=Teste,artist=Joana");
    probe::probe(&flac).expect("the FLAC plays while the decoders are there");
    let removed = remove_the_flac_decoders();
    assert!(
        !removed.is_empty(),
        "this machine has a FLAC decoder to take away"
    );
    let (technical, kind) = read(&flac);
    let Failure::Unsupported(name) = &kind else {
        panic!("a missing decoder is said as one, not {kind:?} (GStreamer said: {technical})");
    };
    let name = name.clone().expect("the format is named when GStreamer says it");
    assert!(
        name.to_lowercase().contains("flac"),
        "the format is named: {name}"
    );
    assert!(
        kind.sentence().contains(&name)
            && kind
                .sentence()
                .starts_with("Este computador não sabe tocar o formato"),
        "{}",
        kind.sentence()
    );

    // the same words in English and in Spanish, from the catalogues compiled the way the package will
    let locale = temp();
    compile_catalogues(locale.path());
    let kinds = [
        Failure::NotMedia,
        Failure::Unsupported(Some("FLAC".into())),
        Failure::Unsupported(None),
        Failure::Unreadable,
        Failure::Damaged,
        Failure::Other,
    ];
    let portuguese: Vec<String> = kinds.iter().map(Failure::sentence).collect();
    let mut said = Vec::new();
    for (lang, expected) in [
        ("en", "It is not a sound or video file."),
        ("es", "No es un archivo de sonido ni de video."),
    ] {
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        let sentences: Vec<String> = kinds.iter().map(Failure::sentence).collect();
        assert_eq!(sentences[0], expected);
        for (at, sentence) in sentences.iter().enumerate() {
            assert_ne!(
                sentence, &portuguese[at],
                "{lang}: {:?} is not translated",
                kinds[at]
            );
            assert!(!sentence.contains("{}"), "{lang}: {sentence}");
        }
        assert!(sentences[1].contains("FLAC"), "{lang}: {}", sentences[1]);
        said.push(sentences);
    }
    assert_ne!(said[0], said[1], "the two languages are not the same");
}
