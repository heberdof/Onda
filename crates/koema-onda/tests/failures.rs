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

/// The FLAC file with this comment and no other, whole and with its sound spoilt.
fn with_a_comment(flac: &[u8], comment: &str) -> (Vec<u8>, Vec<u8>) {
    let size = |size: usize| u32::try_from(size).unwrap();
    let mut body = size(0).to_le_bytes().to_vec();
    body.extend(size(1).to_le_bytes());
    body.extend(size(comment.len()).to_le_bytes());
    body.extend(comment.as_bytes());
    // the mark of the file and its first block, which says the format; then the comment, as the last block
    let mut whole = flac[..42].to_vec();
    whole[4] &= 0x7f;
    whole.push(0x84);
    whole.extend(&size(body.len()).to_be_bytes()[1..]);
    whole.extend(body);
    let mut at = 4;
    while flac[at] & 0x80 == 0 {
        at += 4 + u32::from_be_bytes([0, flac[at + 1], flac[at + 2], flac[at + 3]]) as usize;
    }
    at += 4 + u32::from_be_bytes([0, flac[at + 1], flac[at + 2], flac[at + 3]]) as usize;
    let mut broken = whole.clone();
    whole.extend(&flac[at..]);
    broken.extend(flac[at..].iter().map(|byte| byte ^ 0x55));
    (whole, broken)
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
    // songs whose comment has addresses, one to a line: they point to nothing
    let (with_shop, broken_shop) = (path_in(&dir, "loja.flac"), path_in(&dir, "loja-ruim.flac"));
    // (at 44,100 Hz the head of a FLAC has the byte of a new line in it, which would hide the comment)
    let shop = path_in(&dir, "loja-sem-nada.flac");
    let format = Format {
        rate: 48_000,
        ..FORMATS[0]
    };
    make_tone(&shop, format, 0.3, 440, "title=Teste");
    let (whole, broken) = with_a_comment(
        &std::fs::read(&shop).unwrap(),
        "DESCRIPTION=Loja: https://loja.example.com\nhttps://banda.example.com\nObrigado",
    );
    std::fs::write(&with_shop, whole).unwrap();
    std::fs::write(&broken_shop, broken).unwrap();
    probe::probe(&with_shop).expect("the FLAC with the comment plays");
    assert_eq!(read(&broken_shop).1, Failure::Damaged);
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

    assert_eq!(read(&with_shop).1, kind, "the comment changes nothing");

    // a letter with the name of a song, and addresses in it
    let letter = path_in(&dir, "carta.mp3");
    std::fs::write(&letter, "Loja: http://a.example.com\nhttp://b.example.com\n").unwrap();
    assert_eq!(read(&letter).1, Failure::NotMedia);

    // a file that only points to the internet says so, whatever its kind
    let film = |address: &str| {
        let sized = |size: usize| u32::try_from(size).unwrap().to_be_bytes();
        let atom = |kind: &str, body: &[u8]| [&sized(body.len() + 8), kind.as_bytes(), body].concat();
        let to = [
            &b"\0\0\0\0url "[..],
            &sized(address.len() + 1),
            address.as_bytes(),
            b"\0",
        ]
        .concat();
        atom("moov", &atom("rmra", &atom("rmda", &atom("rdrf", &to))))
    };
    let made = |name: &str, address: &str| {
        match name {
        "lista.mp3" => format!("{address}\n").into_bytes(),
        "hls.mp3" => format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\n{address}\n").into_bytes(),
        "dash.mp4" => format!("<?xml version=\"1.0\"?><MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" type=\"static\"><Period><BaseURL>{address}</BaseURL></Period></MPD>").into_bytes(),
        "smooth.wma" => format!("<?xml version=\"1.0\"?><SmoothStreamingMedia MajorVersion=\"2\"><StreamIndex Type=\"audio\" Url=\"{address}\"/></SmoothStreamingMedia>").into_bytes(),
        "asx.wma" => format!("<asx version=\"3.0\"><entry><ref href=\"{address}\"/></entry></asx>").into_bytes(),
        "filme.mov" => film(address),
        "sdp.mp3" => format!("v=0\no=- 0 0 IN IP4 203.0.113.9\ns=x\nu={address}\nc=IN IP4 203.0.113.9\nt=0 0\nm=audio 5004 RTP/AVP 0\n").into_bytes(),
        _ => unreachable!(),
    }
    };
    for name in [
        "lista.mp3",
        "hls.mp3",
        "dash.mp4",
        "smooth.wma",
        "asx.wma",
        "filme.mov",
    ] {
        for (address, far) in [
            ("https://radio.example.com/a", true),
            ("http://192.168.0.10/a", false),
            ("file:///musicas/a.wav", false),
        ] {
            let path = path_in(&dir, name);
            std::fs::write(&path, made(name, address)).unwrap();
            let kind = read(&path).1;
            assert_eq!(kind == Failure::Elsewhere, far, "{name} with {address}: {kind:?}");
        }
    }
    // an SDP names a machine, often of the house: it keeps the sentence it had
    let sdp = path_in(&dir, "sdp.mp3");
    std::fs::write(&sdp, made("sdp.mp3", "https://radio.example.com/a")).unwrap();
    assert_eq!(read(&sdp).1, Failure::Unsupported(Some("SDP".into())));
    assert_eq!(
        Failure::Elsewhere.sentence(),
        "Este arquivo aponta para um endereço da internet, e o Onda só toca o que está neste computador."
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
        Failure::Elsewhere,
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
    let elsewhere = said.iter().map(|sentences| sentences.last().unwrap().as_str());
    assert_eq!(
        elsewhere.collect::<Vec<_>>(),
        [
            "This file points to an address on the internet, and Onda only plays what is on this computer.",
            "Este archivo apunta a una dirección de internet, y Onda solo reproduce lo que está en este equipo.",
        ]
    );
    assert_ne!(said[0], said[1], "the two languages are not the same");
}
